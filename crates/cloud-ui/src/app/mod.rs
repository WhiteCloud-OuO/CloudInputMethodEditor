//! 独立窗口宿主：普通 Win32 窗口 + 消息循环 + `Document` 渲染。
//!
//! 现有窗口模板都是 IME 悬浮窗（`WS_POPUP | TOPMOST | NOACTIVATE`）。这里补的是**普通应用窗口**：
//! 有系统边框、任务栏项和正常激活语义，让 `cloud-ui` 能作为独立 exe 的 UI 库使用。
//!
//! 用法：
//!
//! ```ignore
//! struct Demo;
//!
//! impl Application for Demo {
//!     fn update(&mut self, ctx: &mut Context) {
//!         for event in ctx.events() { /* 处理输入 */ }
//!     }
//!
//!     fn view(&mut self, ctx: &Context) -> cloud_ui_render::Document {
//!         let (width, height) = ctx.size();
//!         cloud_ui_render::Document::empty(width, height)
//!     }
//! }
//!
//! run_native(WindowOptions::default(), Demo)?;
//! ```

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use cloud_ui_render::{Document, FontSlot, HitShape, Region, ScrollAxis, ScrollTarget, Shadow};
use windows::Win32::Foundation::{
    CloseHandle, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, WAIT_FAILED, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, ClientToScreen, EndPaint, InvalidateRect, PAINTSTRUCT, ScreenToClient, UpdateWindow,
};
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::Threading::{
    CancelWaitableTimer, CreateEventW, CreateWaitableTimerExW, INFINITE, SetEvent,
    SetWaitableTimerEx, TIMER_ALL_ACCESS,
};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForSystem, GetDpiForWindow,
    SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::Ime::{
    CANDIDATEFORM, CFS_CANDIDATEPOS, CFS_POINT, COMPOSITIONFORM, GCS_COMPSTR, GCS_RESULTSTR, HIMC,
    IME_COMPOSITION_STRING, ImmAssociateContext, ImmCreateContext, ImmGetCompositionStringW,
    ImmGetContext, ImmReleaseContext, ImmSetCandidateWindow, ImmSetCompositionWindow,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
    VK_CONTROL, VK_SHIFT,
};
use windows::Win32::UI::Shell::{
    DragAcceptFiles, DragFinish, DragQueryFileW, DragQueryPoint, HDROP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DBLCLKS, ChangeWindowMessageFilterEx, CreateCaret, CreateIconFromResourceEx,
    CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyWindow, DispatchMessageW, GWL_EXSTYLE,
    GetClientRect, GetCursorPos, GetSystemMetrics, GetWindowLongPtrW, GetWindowRect, HICON,
    HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTCLIENT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT,
    HTTOPRIGHT, HTTRANSPARENT, HideCaret, ICON_BIG, ICON_SMALL, IDC_ARROW, IDC_IBEAM, IDC_SIZENESW,
    IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE, IMAGE_ICON, IsIconic, IsWindowVisible, IsZoomed,
    KillTimer, LR_DEFAULTCOLOR, LR_LOADFROMFILE, LoadCursorW, LoadImageW, MA_NOACTIVATE,
    MINMAXINFO, MSG, MSGFLT_ALLOW, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE,
    PeekMessageW, PostMessageW, PostQuitMessage, QS_ALLINPUT, RegisterWindowMessageW, SC_MOVE,
    SC_SIZE, SIZE_MINIMIZED, SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON, SW_HIDE, SW_MAXIMIZE,
    SW_MINIMIZE, SW_RESTORE, SW_SHOW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SendMessageW, SetCaretPos, SetCursor, SetForegroundWindow, SetTimer,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage, WM_CAPTURECHANGED, WM_CHAR,
    WM_CLOSE, WM_COPYDATA, WM_DESTROY, WM_DPICHANGED, WM_DROPFILES, WM_ERASEBKGND, WM_EXITSIZEMOVE,
    WM_GETMINMAXINFO, WM_IME_CHAR, WM_IME_COMPOSITION, WM_IME_ENDCOMPOSITION, WM_IME_NOTIFY,
    WM_IME_STARTCOMPOSITION, WM_INPUTLANGCHANGE, WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDBLCLK, WM_MBUTTONDOWN, WM_MBUTTONUP,
    WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_MOVE, WM_NCCALCSIZE, WM_NCDESTROY,
    WM_NCHITTEST, WM_NCLBUTTONDBLCLK, WM_NCLBUTTONDOWN, WM_PAINT, WM_QUIT, WM_RBUTTONDOWN,
    WM_RBUTTONUP, WM_SETCURSOR, WM_SETFOCUS, WM_SETICON, WM_SHOWWINDOW, WM_SIZE, WM_SYSCOMMAND,
    WM_TIMER, WNDCLASSEXW, WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOPMOST,
    WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_THICKFRAME,
};
use windows::core::ComObject;
use windows::core::{HSTRING, PCWSTR, Result, w};

use crate::RenderSettings;
use crate::layered;
use crate::monitor;
use crate::painter::{Painter, SharedPainter};
use crate::window::module_handle;
use crate::window_class::WindowClass;

mod tray;

use crate::mask::{MaskWindow, WindowMask};
use crate::view::{CLOSE_ACTION, MAXIMIZE_ACTION, MINIMIZE_ACTION, RESIZE_BORDER};
use tray::TrayIcon;
pub use tray::{TrayEvent, TrayMenuItem, TrayOptions};

/// 托盘图标的回调消息。
const WM_TRAY_ICON: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 0x50;

/// 让辅助窗口把滚轮转给自己滚动条的消息（`lparam` 是 `f32` 的位模式）。
const WM_SCROLL_BY: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 0x51;
/// 后台线程投递用户事件后唤醒 UI 线程的消息。
const WM_USER_EVENT: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 0x52;

/// `Document.animating` 时每 16ms 触发一次的动画定时器。
const ANIMATION_TIMER_ID: usize = 1;
/// 光标闪烁 / 低频重绘计时器。
const CARET_TIMER_ID: usize = 2;

/// 窗口高度动画的帧间隔（毫秒）。14ms ≈ 71fps；`WM_TIMER` 默认按 15.6ms 对齐、
/// 还会被系统合并（实测最多 64fps），所以动画改用可等待定时器驱动：
/// `SetWaitableTimerEx` 容差传 0 不参与合并，动画期间再用 `timeBeginPeriod(1)`
/// 把系统时钟精度提到 1ms。
const WINDOW_ANIMATION_FRAME_MS: u32 = 14;

/// 滚轮平滑动画时长；每帧由 `ANIMATION_TIMER_ID` 推进。
const SCROLL_ANIMATION: Duration = Duration::from_millis(140);

/// 关闭淡出时长（与短语编辑窗口的透明淡入淡出一致）。
const CLOSE_FADE: Duration = Duration::from_millis(220);

thread_local! {
    /// 同一个 UI 线程上所有应用窗口，按 HWND 找；窗口过程只碰自己那块。
    static WINDOWS: RefCell<HashMap<isize, Rc<RefCell<AppWindow>>>> = RefCell::new(HashMap::new());

    /// HWND → 自绘阴影边距。`Application::update` 期间 `WINDOWS` 已被可变借用，
    /// 位置 API 从这里读边距，避免再借一次 `AppWindow`。
    static SHADOW_MARGINS: RefCell<HashMap<isize, i32>> = RefCell::new(HashMap::new());

    /// 在窗口过程里新开的窗口先登记，等这一帧的借用结束再 `ShowWindow`（避免同步焦点消息重入）。
    static PENDING_SHOW: RefCell<Vec<isize>> = const { RefCell::new(Vec::new()) };

    /// 窗口高度动画用的可等待定时器；第一次有动画时创建，进程内复用。
    static ANIMATION_TIMER: RefCell<Option<HANDLE>> = const { RefCell::new(None) };

    /// 最后一个窗口销毁时是否退出消息循环：`run_native` 是，`run_host` 否（要等 `quit`）。
    static QUIT_WHEN_EMPTY: Cell<bool> = const { Cell::new(true) };
}

static CLASS: WindowClass = WindowClass::new();

/// 独立窗口的创建参数。尺寸单位是逻辑点（96 DPI 下的像素）。
/// 窗口 / 任务栏图标来源。
#[derive(Debug, Clone)]
pub enum WindowIcon {
    /// 当前 exe 里的图标资源 ID（`winresource` 写入的 ID 1 等）。
    Resource(u16),
    /// 外部 `.ico` 文件。
    File(PathBuf),
    /// 内嵌的 `.ico` 文件字节。
    Bytes(Vec<u8>),
}

#[derive(Debug, Clone)]
pub struct WindowOptions {
    /// 窗口标题。
    pub title: String,

    /// 窗口 / 任务栏图标；`None` = 不主动设置，沿用系统默认。
    pub icon: Option<WindowIcon>,

    /// 初始客户区尺寸（点）。
    pub size: (f32, f32),

    /// 初始可见界面（客户区，不含阴影白边）左上角，物理像素、相对虚拟桌面；
    /// `None` = 所在工作区居中。
    pub position: Option<(i32, i32)>,

    /// 位置记忆文件；`Some` 时启动读取上次位置（`position` 为 `None` 时），
    /// 拖动结束 / 窗口销毁时写回。存的是可见界面左上角，不含阴影白边。
    /// 父目录不存在会自动创建。
    ///
    /// 恢复前会检查旧坐标是否还在某台显示器上，避免拔掉副屏后窗口跑到屏幕外。
    pub remember_position: Option<PathBuf>,

    /// 最小客户区宽度（点）；`None` = 用创建时的 `size.0`。
    pub minimum_width: Option<f32>,

    /// 最小客户区高度（点）；`None` = 用创建时的 `size.1`。
    pub minimum_height: Option<f32>,

    /// 初始窗口不透明度（0.0 - 1.0）；缺省 1.0（完全不透明）。
    pub opacity: f32,

    /// 是否启用窗口高度动画：出现时高度从 1 点长到目标高度，
    /// 关闭前先缩回 1 点再销毁；缺省 false（不启用）。
    pub use_window_animation: bool,

    /// 窗口高度动画时长（毫秒）；缺省 220。出现和收起共用。
    pub window_animation_time: u32,

    /// 是否显示标题栏关闭按钮；缺省 true。
    pub show_close: bool,

    /// 是否显示标题栏最大化 / 还原按钮；缺省 true。
    pub show_maximize: bool,

    /// 是否显示标题栏最小化按钮；缺省 true。
    pub show_minimize: bool,

    /// 是否允许鼠标拖拽窗口边缘改变尺寸；缺省 false，由布局文件显式开启。
    pub allow_resize: bool,

    /// 是否置顶；缺省 false。
    pub top_most: bool,

    /// 创建后不抢焦点（`WS_EX_NOACTIVATE` + 点击不激活）；缺省 false。
    ///
    /// 弹出列表 / 工具面板用：点它时键盘焦点留在原窗口。
    pub no_activate: bool,

    /// 是否允许用户拖动窗口；缺省 true。`false` 时忽略标题栏拖动与系统菜单移动。
    ///
    /// 缩放由 [`WindowOptions::allow_resize`] 单独控制。
    pub movable: bool,

    /// 是否在窗口外画一圈阴影；缺省 true。
    pub shadow: bool,

    /// 窗口圆角半径（点）；同时用于窗口阴影轮廓。
    pub corner_radius: f32,

    /// 自绘标题栏高度（点）；`Some` 时这一段空白可拖动、可双击最大化。
    ///
    /// 标题栏里的按钮区域仍算客户区，所以在 `View::title_bar` 的按钮上点击不会被当成拖动。
    pub caption_height: Option<f32>,

    /// 通知区域（托盘）图标；窗口创建时注册，窗口销毁时移除。
    pub tray: Option<TrayOptions>,

    /// 窗口内容蒙版；`None` 表示没有蒙版。只覆盖客户区，不拦截鼠标 / 键盘。
    pub mask: Option<WindowMask>,

    /// 字体、主题与候选窗尺寸；独立应用一般用默认值。
    pub render_settings: RenderSettings,
}

impl Default for WindowOptions {
    fn default() -> Self {
        Self {
            title: "Cloud UI".to_owned(),
            icon: None,
            size: (800.0, 600.0),
            position: None,
            remember_position: None,
            minimum_width: None,
            minimum_height: None,
            opacity: 1.0,
            use_window_animation: false,
            window_animation_time: 220,
            show_close: true,
            show_maximize: true,
            show_minimize: true,
            allow_resize: false,
            top_most: false,
            no_activate: false,
            movable: true,
            shadow: true,
            corner_radius: 8.0,
            caption_height: None,
            tray: None,
            mask: None,
            render_settings: RenderSettings::default(),
        }
    }
}

impl WindowOptions {
    /// 实际生效的最小客户区尺寸（点）：哪一维没设就用创建时的 `size`。
    pub fn minimum_size(&self) -> (f32, f32) {
        (
            self.minimum_width.unwrap_or(self.size.0),
            self.minimum_height.unwrap_or(self.size.1),
        )
    }

    /// 实际创建的客户区尺寸：不小于最小尺寸。
    pub fn initial_size(&self) -> (f32, f32) {
        let (minimum_width, minimum_height) = self.minimum_size();
        (
            self.size.0.max(minimum_width),
            self.size.1.max(minimum_height),
        )
    }
}

/// 独立窗口里的一次输入 / 尺寸变化 / 文件拖放。
#[derive(Debug, Clone)]
pub enum AppEvent {
    /// 客户区尺寸变化（点）。
    Resized { width: f32, height: f32 },

    /// 窗口在屏幕上移动了；辅助窗口需要重新锚定。
    Moved,

    /// 鼠标移动（点）。
    MouseMoved { x: f32, y: f32 },

    /// 鼠标离开客户区；`View::pointer` 的悬停状态应清掉。
    MouseLeft,

    /// 鼠标按键按下 / 松开（点）。
    MouseButton {
        button: MouseButton,
        pressed: bool,
        x: f32,
        y: f32,
    },

    /// 左键在某个 `View` 按钮 / 区域里触发；`name` 是 `View::button` 的名字。
    ///
    /// 普通按钮 / 区域在按下并松开时派；单选按钮、复选框、开关在按下时就派。
    RegionClicked(String),

    /// 单选按钮被点击、而且原来未选中（`value` 变成 `true`）。
    ///
    /// 同组其他按钮的 `false` 由应用在收到本事件后自己设置；只点击已经选中的按钮不会触发。
    RadioButtonChanged {
        name: String,
        group: String,
        value: bool,
    },

    /// 按钮滑轨的选中项被单击，`selected_index` 是 `list` 下标。
    ButtonSlideRailSelectedIndexChanged { name: String, selected_index: u16 },

    /// 鼠标滚轮在按钮滑轨上滚动；`delta < 0` 上一项，`delta > 0` 下一项。
    ButtonSlideRailWheel { name: String, delta: i32 },

    /// 复选框被按下；`value` 是切换后的新值（在原来状态上取反）。
    CheckBoxChanged { name: String, value: bool },

    /// 开关被按下；`value` 是切换后的新值（在原来状态上取反）。
    SwitchChanged { name: String, value: bool },

    /// 数值滑轨的滑块被拖动；`value` 是夹在 `minimum..=maximum` 之间的新值。
    SlideRailChanged { name: String, value: i64 },

    /// 下拉式按钮的非编辑区域被按下；`expanded` 是切换后的状态。
    DropDownButtonChanged { name: String, expanded: bool },

    /// 左键双击某个区域；`name` 与 [`RegionClicked`](Self::RegionClicked) 相同
    /// （文本列表的可见行是 `名字#原下标`）。
    RegionDoubleClicked(String),

    /// 滚轮；`delta` 的 `1.0` = 一格（原始 120 增量已在窗口壳里归一）。
    MouseWheel { delta: f32 },

    /// 键按下 / 松开；`vk` 是 Win32 虚拟键码。
    Key { vk: u32, pressed: bool },

    /// 字符输入。
    Text(String),

    /// 输入法组合串更新（自绘编辑框）；组合期间不写入正文。
    ImePreedit(String),

    /// 输入法提交文本（自绘编辑框）。
    ImeCommit(String),

    /// 输入法取消组合。
    ImeCancel,

    /// TSF 文本存储改了整段文本（自绘编辑框）；偏移是 UTF-8 字节偏移。
    ImeStore {
        name: String,
        text: String,
        anchor: usize,
        caret: usize,
    },

    /// TSF 文本存储只移动了选区（自绘编辑框）；偏移是 UTF-8 字节偏移。
    ImeSelection {
        name: String,
        anchor: usize,
        caret: usize,
    },

    /// 托盘图标事件。
    Tray(TrayEvent),

    /// 窗口获得 / 失去焦点。
    Focused(bool),

    /// 外部文件被拖放进窗口（`WM_DROPFILES`）：`(x, y)` 是客户区内容坐标（点），
    /// `paths` 是拖入的文件 / 目录路径。`AppLayout` 用坐标命中 `basket` 控件。
    FilesDropped { x: f32, y: f32, paths: Vec<PathBuf> },
}

/// 主窗口客户区可用的鼠标指针形状。
///
/// 应用在 `update` 里通过 [`Context::set_cursor`] 设置；`None` 表示箭头。
/// `AppLayout` 会在指针移到面板四边 / 四角时自动设置对应的缩放指针。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CursorKind {
    #[default]
    Arrow,
    SizeNs,
    SizeEw,
    SizeNwse,
    SizeNesw,
    /// 文本编辑态（I 型光标）。
    IBeam,
}

/// 鼠标按键。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

/// 窗口命令：从 `Context` 里排队，等这一帧的借用结束再执行，
/// 避免 `ShowWindow` / `DestroyWindow` 同步回调把 `APP_WINDOW` 再借一次。
#[derive(Debug, Clone, Copy)]
enum WindowCommand {
    Minimize,
    ToggleMaximize,
    Show,
    Hide,
    Close,
    SetNoActivate(bool),
}

/// 独立窗口应用。
pub trait Application {
    /// 处理这一帧之前累积的事件。
    fn update(&mut self, ctx: &mut Context);

    /// 返回这一帧要画的内容；尺寸按 [`Context::size`] 的客户区来。
    fn view(&mut self, ctx: &Context) -> Document;
}

/// 应用在 [`Application::update`] / [`Application::view`] 里能看到的窗口状态。
pub struct Context {
    events: Vec<AppEvent>,
    user_events: Vec<UserEvent>,
    dispatcher: Dispatcher,
    size: (f32, f32),
    dpi: u32,
    hwnd: HWND,
    /// 上一帧的命中区域；`update` 里给辅助窗口定位用。
    regions: Vec<Region>,
    /// 内容区四周的阴影留白（客户区像素）。
    margin: i32,
    close: Cell<bool>,
    command: Cell<Option<WindowCommand>>,
    mask: Cell<Option<WindowMask>>,
    /// 本帧设置的光标；`None` = 箭头。
    cursor: Cell<Option<CursorKind>>,
    /// 本帧设置的不透明度（0–1）；`None` = 不改。窗口壳在 update 之后应用。
    opacity: Cell<Option<f32>>,
    /// 标题栏关闭 / Esc 关闭时是否由窗口壳做透明淡出，而不是立即销毁。
    close_fade: Cell<bool>,
    /// 下一帧的延迟重绘请求（例如光标闪烁）。
    redraw_after: Cell<Option<Duration>>,
    /// 自绘文本编辑框的光标区域（窗口内容坐标、点）；IME 候选窗用。
    ime_caret: Cell<Option<(f32, f32, f32, f32)>>,
    /// 当前焦点是数字编辑框：窗口壳要禁用输入法上下文。
    ime_disabled: Cell<bool>,
    painter: SharedPainter,
}

impl Context {
    /// 这一帧要处理的事件。
    pub fn events(&self) -> &[AppEvent] {
        &self.events
    }

    /// 取走后台线程投递来的用户事件；取走即清空。
    pub fn take_user_events(&mut self) -> Vec<UserEvent> {
        std::mem::take(&mut self.user_events)
    }

    /// 可克隆、可跨线程的投递句柄；后台线程用它把结果送回 UI 线程。
    pub fn dispatcher(&self) -> Dispatcher {
        self.dispatcher.clone()
    }

    /// 把一条用户事件投递到下一帧；等价于 `self.dispatcher().post(event)`。
    pub fn post<T: Any + Send>(&self, event: T) {
        self.dispatcher.post(event);
    }

    /// 客户区尺寸（点）。
    pub fn size(&self) -> (f32, f32) {
        self.size
    }

    /// 当前窗口的 `WindowId`；位置记忆 / 移动窗口用。
    pub fn window_id(&self) -> WindowId {
        WindowId(self.hwnd.0 as isize)
    }

    /// 当前窗口可见界面（客户区，不含阴影白边）左上角（物理像素）；
    /// 窗口已关闭时为 `None`。
    pub fn position(&self) -> Option<(i32, i32)> {
        self.window_id().position()
    }

    /// 把当前窗口可见界面左上角移到 `(x, y)`（物理像素），尺寸不变。
    pub fn set_position(&self, position: (i32, i32)) {
        self.window_id().set_position(position);
    }

    /// 相对当前位置移动 `(dx, dy)`（物理像素）。
    pub fn move_by(&self, delta: (i32, i32)) {
        self.window_id().move_by(delta);
    }

    /// 把当前窗口贴到目标窗口的对齐点，再偏移 `offset`（物理像素）。
    ///
    /// 返回移动后的外框左上角；目标窗口不存在时返回 `None` 且不动。
    pub fn set_position_relative_to(
        &self,
        target: &crate::WindowTarget,
        anchor: crate::AnchorPoint,
        offset: (i32, i32),
    ) -> Option<(i32, i32)> {
        self.window_id()
            .set_position_relative_to(target, anchor, offset)
    }

    /// 内容区四周的阴影留白（客户区像素）；无边框窗口的辅助窗口定位要用。
    pub fn shadow_margin(&self) -> i32 {
        self.margin
    }

    /// 上一帧某个区域在屏幕上的矩形（物理像素）；找不到返回 `None`。
    ///
    /// 区域坐标是内容点，这里按 DPI / 阴影留白换算成屏幕像素，给辅助窗口定位用。
    pub fn region_screen_rect(&self, name: &str) -> Option<(i32, i32, i32, i32)> {
        let region = self
            .regions
            .iter()
            .rev()
            .find(|region| region.name == name)?;
        let bounds = shape_bounds(&region.shape)?;
        let scale = self.dpi as f32 / 96.0;
        let mut origin = POINT {
            x: self.margin,
            y: self.margin,
        };
        unsafe {
            let _ = ClientToScreen(self.hwnd, &mut origin);
        }
        Some((
            origin.x + (bounds.0 * scale).round() as i32,
            origin.y + (bounds.1 * scale).round() as i32,
            (bounds.2 * scale).round() as i32,
            (bounds.3 * scale).round() as i32,
        ))
    }

    /// 当前窗口 DPI（96 = 100%）。
    pub fn dpi(&self) -> u32 {
        self.dpi
    }

    /// 量一段文字（点）：`View::build` 的布局用。
    pub fn measure_text(&self, text: &str, slot: FontSlot, size: f32) -> (f32, f32) {
        self.measure_text_family(text, slot, size, None, true)
    }

    /// 带字族覆盖 / 连字开关的测量；`family = None` 时用槽位默认字族。
    pub fn measure_text_family(
        &self,
        text: &str,
        slot: FontSlot,
        size: f32,
        family: Option<&str>,
        ligatures: bool,
    ) -> (f32, f32) {
        self.painter
            .borrow_mut()
            .as_mut()
            .map(|painter| painter.measure_text_family(text, slot, size, family, ligatures))
            .unwrap_or((0.0, 0.0))
    }

    /// 整形一段文字（供编辑框使用）；没有渲染器时返回空结果。
    #[allow(clippy::too_many_arguments)]
    pub fn shape_text(
        &self,
        text: &str,
        slot: FontSlot,
        size: f32,
        family: Option<&str>,
        ligatures: bool,
        style: &cloud_ui_text::LayoutStyle,
    ) -> cloud_ui_text::ShapedText {
        self.painter
            .borrow_mut()
            .as_mut()
            .map(|painter| painter.shape_text(text, slot, size, family, ligatures, style))
            .unwrap_or_default()
    }

    /// 按字族名加载系统字体（字体预览用）；已加载或不可用时返回 `false`。
    pub fn load_font_family(&self, family: &str) -> bool {
        self.painter
            .borrow_mut()
            .as_mut()
            .is_some_and(|painter| painter.load_font_family(family))
    }

    /// 请求下一帧重画。输入事件本身已经会触发重画，这里给定时器 / 异步状态用。
    pub fn request_redraw(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    /// 请求关闭窗口。
    pub fn close(&self) {
        self.close.set(true);
    }

    /// 窗口句柄（`SetForegroundWindow` 这类调用自己用）。
    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// 窗口是否最大化 / 还原态。
    pub fn is_maximized(&self) -> bool {
        unsafe { IsZoomed(self.hwnd).as_bool() }
    }

    /// 最小化窗口。
    pub fn minimize(&self) {
        self.command.set(Some(WindowCommand::Minimize));
    }

    /// 最大化 / 还原切换。
    pub fn toggle_maximize(&self) {
        self.command.set(Some(WindowCommand::ToggleMaximize));
    }

    /// 显示窗口并提到前台。
    pub fn show(&self) {
        self.command.set(Some(WindowCommand::Show));
    }

    /// 隐藏窗口（例如收进托盘）。
    pub fn hide(&self) {
        self.command.set(Some(WindowCommand::Hide));
    }

    /// 打开 / 关闭「不抢焦点」：`true` 时窗口加上 `WS_EX_NOACTIVATE`，点击不再激活它。
    ///
    /// 默认值来自 [`WindowOptions::no_activate`]；工具面板切到需要键盘输入的页时临时关掉，
    /// 离开时再打开。
    pub fn set_no_activate(&self, no_activate: bool) {
        self.command
            .set(Some(WindowCommand::SetNoActivate(no_activate)));
    }

    /// 当前窗口蒙版。
    pub fn mask(&self) -> Option<WindowMask> {
        self.mask.get()
    }

    /// 设置窗口蒙版；`None` 关闭。`update` 返回后、这一帧贴图前生效。
    pub fn set_mask(&self, mask: Option<WindowMask>) {
        self.mask.set(mask);
    }

    /// 设置鼠标指针；`None` 恢复箭头。`update` 返回后生效。
    pub fn set_cursor(&self, cursor: Option<CursorKind>) {
        self.cursor.set(cursor);
    }

    /// 设置窗口不透明度（0.0–1.0）。`update` 返回后、这一帧贴图前生效。
    ///
    /// 自己给自己做淡入 / 淡出用；给**别的**窗口改不透明度仍用 [`WindowId::set_opacity`]。
    pub fn set_opacity(&self, opacity: f32) {
        self.opacity.set(Some(opacity.clamp(0.0, 1.0)));
    }

    /// 关闭时由窗口壳做 220ms 透明淡出；标题栏关闭按钮、`ctx.close()` 与 Alt+F4 都走这条路。
    /// 缺省关闭（立即销毁），和以前一样。
    pub fn set_close_fade(&self, enabled: bool) {
        self.close_fade.set(enabled);
    }

    /// 请求在 `delay` 后重绘一次；用于光标闪烁等低频刷新。
    pub fn request_redraw_after(&self, delay: Duration) {
        self.redraw_after.set(Some(delay));
    }

    /// 报告自绘文本光标区域，窗口壳用它定位 IME 候选窗。
    pub fn set_ime_caret(&self, area: Option<(f32, f32, f32, f32)>) {
        self.ime_caret.set(area);
    }

    /// 当前焦点是数字编辑框：窗口壳在下一帧禁用输入法上下文。
    pub fn set_ime_disabled(&self, disabled: bool) {
        self.ime_disabled.set(disabled);
    }

    /// Shift 是否按下；自绘编辑框按词选择 / 移动用。
    pub fn shift_down(&self) -> bool {
        key_down(VK_SHIFT)
    }

    /// Ctrl 是否按下；自绘编辑框的全选 / 复制 / 按词移动用。
    pub fn ctrl_down(&self) -> bool {
        key_down(VK_CONTROL)
    }

    /// 再开一个普通窗口（同一个 UI 线程、同一个消息循环）。
    ///
    /// 新窗口关闭后不影响已有窗口；最后一个窗口关闭时 `run_native` 的消息循环退出。
    /// 建议在 `update` 里调用；失败只记一条日志并返回 `None`。
    pub fn open_window<A>(&self, options: WindowOptions, app: A) -> Option<WindowId>
    where
        A: Application + 'static,
    {
        let (hwnd, window) = match create_window(options, Box::new(app), Some(self.hwnd)) {
            Ok(created) => created,
            Err(error) => {
                tracing::warn!(%error, "打开第二个窗口失败");
                return None;
            }
        };
        let id = WindowId(hwnd.0 as isize);
        register_window(hwnd, window);
        PENDING_SHOW.with(|pending| pending.borrow_mut().push(id.0));
        Some(id)
    }
}

/// 同一 UI 线程上的一块应用窗口。
///
/// 只能在创建它的 UI 线程上使用；窗口关掉后查询返回 `false`，关闭 / 聚焦是空操作。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WindowId(isize);

impl WindowId {
    fn hwnd(self) -> HWND {
        HWND(self.0 as *mut _)
    }

    /// 原生窗口句柄的数值（给外部 `SetWindowPos` 这类调用用）。
    pub fn raw(self) -> isize {
        self.0
    }

    /// 窗口自身的阴影留白（物理像素）；窗口已关闭时为 `None`。
    pub fn shadow_margin(self) -> Option<i32> {
        SHADOW_MARGINS.with(|margins| margins.borrow().get(&self.0).copied())
    }

    /// 让这块窗口重画一帧；`WM_PAINT` 会重新跑 `Application::update` / `view`。
    pub fn request_redraw(self) {
        if self.is_open() {
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd()), None, false);
            }
        }
    }

    /// 可见界面（客户区，不含阴影白边）左上角的屏幕坐标（物理像素）；
    /// 窗口已关闭时为 `None`。
    pub fn position(self) -> Option<(i32, i32)> {
        if !self.is_open() {
            return None;
        }
        let margin = self.shadow_margin().unwrap_or(0);
        let mut rect = RECT::default();
        unsafe { GetWindowRect(self.hwnd(), &mut rect) }.ok()?;
        Some((rect.left + margin, rect.top + margin))
    }

    /// 把可见界面左上角移到 `(x, y)`（物理像素，相对虚拟桌面），尺寸不变。
    ///
    /// 窗口外框会自动扣掉阴影白边；`position()` 与 `set_position()` 的坐标口径一致。
    pub fn set_position(self, position: (i32, i32)) {
        if !self.is_open() {
            return;
        }
        let margin = self.shadow_margin().unwrap_or(0);
        let (x, y) = outer_origin(position, margin);
        unsafe {
            let _ = SetWindowPos(
                self.hwnd(),
                None,
                x,
                y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    /// 相对当前位置移动 `(dx, dy)`（物理像素）。
    pub fn move_by(self, delta: (i32, i32)) {
        if let Some((x, y)) = self.position() {
            self.set_position((x.saturating_add(delta.0), y.saturating_add(delta.1)));
        }
    }

    /// 把窗口贴到目标窗口的对齐点，再偏移 `offset`（物理像素）。
    ///
    /// 目标用 [`crate::WindowTarget`] 描述（句柄 / 进程 ID / 进程名），
    /// `anchor` 决定自身的哪个角或中心对齐过去。两边都按**可见界面**计算，
    /// 不含阴影白边。返回移动后的可见界面左上角；目标窗口不存在、
    /// 当前窗口已关闭时返回 `None`，窗口不动。
    pub fn set_position_relative_to(
        self,
        target: &crate::WindowTarget,
        anchor: crate::AnchorPoint,
        offset: (i32, i32),
    ) -> Option<(i32, i32)> {
        if !self.is_open() {
            return None;
        }
        let target = target.rect()?;
        let margin = self.shadow_margin().unwrap_or(0);
        let mut own = RECT::default();
        unsafe { GetWindowRect(self.hwnd(), &mut own) }.ok()?;
        let own_size = (
            own.right - own.left - margin * 2,
            own.bottom - own.top - margin * 2,
        );
        let position = crate::window_anchor::anchored_position(target, own_size, anchor, offset);
        self.set_position(position);
        Some(position)
    }

    /// 设置窗口不透明度（0.0 - 1.0）并立刻重绘；用于淡入 / 淡出动画。
    pub fn set_opacity(self, opacity: f32) {
        if !self.is_open() {
            return;
        }
        let alpha = opacity_byte(opacity);
        WINDOWS.with(|windows| {
            let windows = windows.borrow_mut();
            let Some(window) = windows.get(&self.0) else {
                return;
            };
            let mut window = window.borrow_mut();
            if window.opacity == alpha {
                return;
            }
            window.opacity = alpha;
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd()), None, false);
            }
        });
    }

    /// 按 `delta` 格平滑滚自己的竖向滚动条；辅助窗口（如 ComboBox 列表）把滚轮转回来用。
    pub fn scroll_by(self, delta: f32) {
        if self.is_open() {
            unsafe {
                let _ = PostMessageW(
                    Some(self.hwnd()),
                    WM_SCROLL_BY,
                    WPARAM(0),
                    LPARAM(delta.to_bits() as isize),
                );
            }
        }
    }

    /// 窗口是否还开着。
    pub fn is_open(self) -> bool {
        WINDOWS.with(|windows| windows.borrow().contains_key(&self.0))
    }

    /// 请求关闭：走 `WM_CLOSE`，和点标题栏的关闭按钮同一条路。
    pub fn close(self) {
        if self.is_open() {
            unsafe {
                let _ = PostMessageW(Some(self.hwnd()), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
    }

    /// 显示窗口并提到前台；`position` 是可见界面左上角（物理像素）。
    ///
    /// 和 [`Self::hide`] 配对，用于宿主从别的窗口 / 后台线程发起的显示请求。
    /// 窗口最小化时先还原。
    pub fn show(self, position: Option<(i32, i32)>) {
        if !self.is_open() {
            return;
        }
        if let Some(position) = position {
            self.set_position(position);
        }
        unsafe {
            if IsIconic(self.hwnd()).as_bool() {
                let _ = ShowWindow(self.hwnd(), SW_RESTORE);
            } else {
                let _ = ShowWindow(self.hwnd(), SW_SHOW);
            }
            let _ = InvalidateRect(Some(self.hwnd()), None, false);
            let _ = SetForegroundWindow(self.hwnd());
        }
    }

    /// 收起窗口（保留窗口状态，之后可以再 [`Self::show`]）。
    pub fn hide(self) {
        if self.is_open() {
            unsafe {
                let _ = ShowWindow(self.hwnd(), SW_HIDE);
            }
        }
    }

    /// 把窗口提到前台。
    pub fn focus(self) {
        if self.is_open() {
            unsafe {
                let _ = SetForegroundWindow(self.hwnd());
            }
        }
    }

    /// 窗口是否最大化。
    pub fn is_maximized(self) -> bool {
        self.is_open() && is_zoomed(self.hwnd())
    }
}

impl From<WindowId> for crate::WindowTarget {
    fn from(window: WindowId) -> Self {
        Self::Handle(window.raw())
    }
}

/// 后台线程投递给 UI 线程的一条用户事件。
///
/// 应用用 [`UserEvent::downcast_ref`] / [`UserEvent::into_inner`] 取回自己的类型；
/// 事件只在 UI 线程的 `Application::update` 里出现。
pub struct UserEvent(Box<dyn Any + Send>);

impl UserEvent {
    pub fn new<T: Any + Send>(value: T) -> Self {
        Self(Box::new(value))
    }

    pub fn downcast_ref<T: Any>(&self) -> Option<&T> {
        self.0.downcast_ref()
    }

    pub fn downcast_mut<T: Any>(&mut self) -> Option<&mut T> {
        self.0.downcast_mut()
    }

    pub fn into_inner<T: Any>(self) -> std::result::Result<T, Self> {
        self.0.downcast::<T>().map(|value| *value).map_err(Self)
    }
}

impl fmt::Debug for UserEvent {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("UserEvent")
    }
}

/// 可克隆、可跨线程的 UI 线程投递句柄。
///
/// 后台线程只拿这个句柄；事件入队后通过窗口消息唤醒 UI 线程。窗口已关闭时
/// `PostMessageW` 会失败，事件随窗口状态一起丢弃。
#[derive(Clone)]
pub struct Dispatcher {
    window: WindowId,
    queue: std::sync::Weak<Mutex<VecDeque<UserEvent>>>,
}

impl Dispatcher {
    /// 把一个 `Send` 值投递到 UI 线程；值在下一帧 `update` 里通过
    /// [`Context::take_user_events`] 取出。窗口已经销毁时直接丢弃。
    pub fn post<T: Any + Send>(&self, event: T) {
        let Some(queue) = self.queue.upgrade() else {
            return;
        };
        queue
            .lock()
            .expect("用户事件队列锁被污染")
            .push_back(UserEvent::new(event));
        unsafe {
            let _ = PostMessageW(
                Some(self.window.hwnd()),
                WM_USER_EVENT,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

/// 打开一个普通窗口并跑消息循环，直到所有窗口关闭。
///
/// 必须在要跑消息循环的那条线程上调用（主线程或专用 UI 线程）；窗口和 `cloud-ui`
/// 的状态都在这个线程上，不能跨线程移动。用 [`Context::open_window`] 可以再开窗口，
/// 共用一个消息循环；没有初始窗口的宿主用 [`run_host`]。
pub fn run_native<A>(options: WindowOptions, app: A) -> Result<()>
where
    A: Application + 'static,
{
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    // TSF 需要 STA；已经初始化成别的 apartment 时不让启动失败，窗口本身照常能跑。
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };

    let no_activate = options.no_activate;
    let (hwnd, window) = create_window(options, Box::new(app), None)?;
    register_window(hwnd, window);
    unsafe {
        if no_activate {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = InvalidateRect(Some(hwnd), None, false);
        } else {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        let _ = UpdateWindow(hwnd);
    }

    QUIT_WHEN_EMPTY.with(|flag| flag.set(true));
    run_message_pump(None, || {});
    shutdown_app_state();
    Ok(())
}

/// 不预先建窗口的宿主线程入口：跑消息循环，窗口由 [`AppHost::open_window`] 建。
///
/// `init` 在消息循环开始前拿到 [`HostWake`]，交给别的线程后每次 `wake()` 都会让
/// 消息循环跑一轮 `on_idle`；`on_idle` 在**宿主线程**上执行，可以建 / 显示 / 收起窗口。
/// 关掉所有窗口不会退出，之后仍可继续 `open_window`；只有调用 [`AppHost::quit`] 才返回。
///
/// ```ignore
/// std::thread::spawn(move || {
///     run_host(
///         |wake| ready.send(wake),
///         |host| {
///             while let Ok(task) = tasks.try_recv() {
///                 task(host);
///             }
///         },
///     )
/// });
/// ```
pub fn run_host<I, F>(init: I, mut on_idle: F) -> Result<()>
where
    I: FnOnce(HostWake),
    F: FnMut(&AppHost),
{
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    // TSF 需要 STA；已经初始化成别的 apartment 时不让启动失败，窗口本身照常能跑。
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };

    let event = unsafe { CreateEventW(None, false, false, PCWSTR::null())? };
    let wake = HostWake {
        event: Arc::new(HostWakeInner(event)),
    };
    init(wake.clone());

    let host = AppHost;
    QUIT_WHEN_EMPTY.with(|flag| flag.set(false));
    run_message_pump(Some(event), || on_idle(&host));
    QUIT_WHEN_EMPTY.with(|flag| flag.set(true));
    drop(wake);
    shutdown_app_state();
    Ok(())
}

/// 宿主线程上的窗口入口：`run_host` 的回调里用，不绑定某一块具体窗口。
///
/// 只能在 `run_host` 的 `on_idle` 里使用；窗口的生命周期仍由 CloudUI 的消息循环管理。
pub struct AppHost;

impl AppHost {
    /// 在宿主线程上新建一块应用窗口并显示。
    ///
    /// 和 [`Context::open_window`] 的区别：不依赖某一块已存在的窗口，宿主可以在
    /// 一个窗口都没有时建第一块。失败只记日志并返回 `None`。
    pub fn open_window<A>(&self, options: WindowOptions, app: A) -> Option<WindowId>
    where
        A: Application + 'static,
    {
        let no_activate = options.no_activate;
        let (hwnd, window) = match create_window(options, Box::new(app), None) {
            Ok(created) => created,
            Err(error) => {
                tracing::warn!(%error, "宿主线程打开窗口失败");
                return None;
            }
        };
        let id = WindowId(hwnd.0 as isize);
        register_window(hwnd, window);
        // 宿主回调不在窗口绘制里，可以当场显示；不需要等别的窗口的 WM_PAINT 来 flush。
        unsafe {
            if no_activate {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                let _ = InvalidateRect(Some(hwnd), None, false);
            } else {
                let _ = ShowWindow(hwnd, SW_SHOW);
                let _ = SetForegroundWindow(hwnd);
            }
            let _ = UpdateWindow(hwnd);
        }
        Some(id)
    }

    /// 当前线程上还有没有打开的窗口。
    pub fn is_empty(&self) -> bool {
        WINDOWS.with(|windows| windows.borrow().is_empty())
    }

    /// 请求宿主消息循环退出。已经打开的窗口随消息循环结束一起清理。
    pub fn quit(&self) {
        unsafe { PostQuitMessage(0) };
    }
}

/// 宿主线程的唤醒句柄：别的线程调用 [`HostWake::wake`] 让 `run_host` 回调再跑一遍。
#[derive(Clone)]
pub struct HostWake {
    event: Arc<HostWakeInner>,
}

struct HostWakeInner(HANDLE);

// 事件句柄本身可以跨线程调用 `SetEvent`；`Arc` 只负责进程内共享同一个内核对象。
unsafe impl Send for HostWakeInner {}
unsafe impl Sync for HostWakeInner {}

impl Drop for HostWakeInner {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

impl HostWake {
    /// 唤醒宿主线程；多次调用会合并成一轮 `on_idle`。
    pub fn wake(&self) {
        unsafe {
            let _ = SetEvent(self.event.0);
        }
    }
}

/// 宿主 / 独立应用共用的一条消息循环。
///
/// `wake` 有值时等它唤醒后跑 `on_idle`；`None` 时只处理窗口消息与动画定时器。
fn run_message_pump(wake: Option<HANDLE>, mut on_idle: impl FnMut()) {
    let mut message = MSG::default();
    loop {
        let timer = ANIMATION_TIMER.with(|timer| *timer.borrow());
        let mut handles = Vec::with_capacity(2);
        if let Some(wake) = wake {
            handles.push(wake);
        }
        if let Some(timer) = timer {
            handles.push(timer);
        }
        let count = handles.len() as u32;
        let wait = unsafe {
            MsgWaitForMultipleObjectsEx(Some(&handles), INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
        };
        if wait != WAIT_FAILED && wait.0 < WAIT_OBJECT_0.0 + count {
            let signaled = handles[(wait.0 - WAIT_OBJECT_0.0) as usize];
            if Some(signaled) == wake {
                on_idle();
            } else {
                advance_animation_frames();
            }
            continue;
        }
        if wait.0 == WAIT_OBJECT_0.0 + count {
            let mut quit = false;
            while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
                if message.message == WM_QUIT {
                    quit = true;
                    break;
                }
                unsafe {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
            if quit {
                break;
            }
            on_idle();
            continue;
        }
        if wait == WAIT_FAILED {
            break;
        }
    }
}

fn shutdown_app_state() {
    ANIMATION_TIMER.with(|timer| {
        if let Some(timer) = timer.borrow_mut().take() {
            unsafe {
                let _ = CloseHandle(timer);
            }
        }
    });
    WINDOWS.with(|windows| windows.borrow_mut().clear());
    SHADOW_MARGINS.with(|margins| margins.borrow_mut().clear());
    PENDING_SHOW.with(|pending| pending.borrow_mut().clear());
}

/// 让窗口高度动画按 [`WINDOW_ANIMATION_FRAME_MS`] 继续推进。
///
/// 不用 `WM_TIMER`：系统消息定时器按 15.6ms 对齐、还会被合并，最多 64fps；
/// 可等待定时器把容差传 0，不参与合并，能稳定按 14ms 触发。
fn start_animation_timer() {
    let timer = ANIMATION_TIMER.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.is_none() {
            match unsafe { CreateWaitableTimerExW(None, PCWSTR::null(), 0, TIMER_ALL_ACCESS.0) } {
                Ok(timer) => *slot = Some(timer),
                Err(error) => {
                    tracing::warn!(%error, "创建窗口动画定时器失败");
                    return None;
                }
            }
        }
        *slot
    });
    let Some(timer) = timer else {
        return;
    };
    // 负数是相对时间，单位 100ns。
    let due = -((WINDOW_ANIMATION_FRAME_MS as i64) * 10_000);
    let period = WINDOW_ANIMATION_FRAME_MS as i32;
    unsafe {
        if let Err(error) = SetWaitableTimerEx(timer, &due, period, None, None, None, 0) {
            tracing::warn!(%error, "启动窗口动画定时器失败");
        }
    }
}

fn cancel_animation_timer() {
    ANIMATION_TIMER.with(|slot| {
        if let Some(timer) = *slot.borrow() {
            unsafe {
                let _ = CancelWaitableTimer(timer);
            }
        }
    });
}

/// 定时器每到一帧：推进所有还在跑高度动画的窗口；全都跑完就停掉定时器。
fn advance_animation_frames() {
    let windows = WINDOWS.with(|windows| {
        windows
            .borrow()
            .iter()
            .map(|(id, window)| (HWND(*id as *mut _), Rc::clone(window)))
            .collect::<Vec<_>>()
    });
    let mut animating = false;
    for (hwnd, window) in windows {
        let destroy = match window.try_borrow_mut() {
            Ok(mut window) => {
                if window.close_fade.is_some() {
                    let destroy = window.advance_close_fade(hwnd);
                    animating |= window.close_fade.is_some();
                    destroy
                } else if window.height_animation.is_some() {
                    let destroy = window.advance_height_animation(hwnd);
                    animating |= window.height_animation.is_some();
                    destroy
                } else {
                    false
                }
            }
            Err(_) => {
                animating = true;
                false
            }
        };
        if destroy {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
    }
    if !animating {
        cancel_animation_timer();
    }
}

/// 可见界面（内容区）左上角 → 窗口外框左上角；外框含四周阴影白边。
fn outer_origin(interface: (i32, i32), margin: i32) -> (i32, i32) {
    (interface.0 - margin, interface.1 - margin)
}

/// 初始窗口外框左上角：`position` 是可见界面坐标，先换成外框再创建；
/// `None` 时让可见界面在工作区内居中（外框同样居中）。
fn initial_window_origin(
    position: Option<(i32, i32)>,
    work: RECT,
    interface_width: i32,
    interface_height: i32,
    margin: i32,
) -> (i32, i32) {
    match position {
        Some(interface) => outer_origin(interface, margin),
        None => {
            let width = interface_width + margin * 2;
            let height = interface_height + margin * 2;
            (
                work.left + ((work.right - work.left - width) / 2).max(0),
                work.top + ((work.bottom - work.top - height) / 2).max(0),
            )
        }
    }
}

/// 0.0 - 1.0 的不透明度换算成图层贴图用的 0 - 255。
fn opacity_byte(opacity: f32) -> u8 {
    (opacity.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn apply_window_icon(hwnd: HWND, icon: Option<&WindowIcon>) -> Vec<HICON> {
    let Some(icon) = icon else {
        return Vec::new();
    };
    let mut handles = Vec::new();
    for (cx_metric, cy_metric, kind) in [
        (SM_CXICON, SM_CYICON, ICON_BIG),
        (SM_CXSMICON, SM_CYSMICON, ICON_SMALL),
    ] {
        let cx = unsafe { GetSystemMetrics(cx_metric) };
        let cy = unsafe { GetSystemMetrics(cy_metric) };
        let loaded: Option<HANDLE> = match icon {
            WindowIcon::Resource(id) => unsafe {
                LoadImageW(
                    Some(module_handle()),
                    PCWSTR(std::ptr::without_provenance::<u16>(*id as usize)),
                    IMAGE_ICON,
                    cx,
                    cy,
                    LR_DEFAULTCOLOR,
                )
                .ok()
            },
            WindowIcon::File(path) => {
                let wide = HSTRING::from(path.as_os_str());
                unsafe {
                    LoadImageW(
                        None,
                        PCWSTR(wide.as_ptr()),
                        IMAGE_ICON,
                        cx,
                        cy,
                        LR_LOADFROMFILE | LR_DEFAULTCOLOR,
                    )
                    .ok()
                }
            }
            WindowIcon::Bytes(bytes) => icon_from_ico(bytes, cx, cy).map(|icon| HANDLE(icon.0)),
        };
        if let Some(handle) = loaded {
            let hicon = HICON(handle.0);
            unsafe {
                SendMessageW(
                    hwnd,
                    WM_SETICON,
                    Some(WPARAM(kind as usize)),
                    Some(LPARAM(hicon.0 as isize)),
                );
            }
            handles.push(hicon);
        }
    }
    handles
}

fn icon_from_ico(bytes: &[u8], cx: i32, cy: i32) -> Option<HICON> {
    if bytes.len() < 6 {
        return None;
    }
    let count = u16::from_le_bytes([bytes[4], bytes[5]]) as usize;
    let directory_end = 6 + count * 16;
    if count == 0 || directory_end > bytes.len() {
        return None;
    }
    let mut best: Option<(i32, usize, usize)> = None;
    for index in 0..count {
        let entry = 6 + index * 16;
        if entry + 16 > bytes.len() {
            break;
        }
        let width = if bytes[entry] == 0 {
            256
        } else {
            bytes[entry] as i32
        };
        let height = if bytes[entry + 1] == 0 {
            256
        } else {
            bytes[entry + 1] as i32
        };
        let size = u32::from_le_bytes(bytes[entry + 8..entry + 12].try_into().ok()?) as usize;
        let offset = u32::from_le_bytes(bytes[entry + 12..entry + 16].try_into().ok()?) as usize;
        if size == 0 || offset + size > bytes.len() {
            continue;
        }
        let score = (width - cx).abs() + (height - cy).abs();
        if best.is_none_or(|(current, _, _)| score < current) {
            best = Some((score, offset, size));
        }
    }
    let (_, offset, size) = best?;
    unsafe {
        CreateIconFromResourceEx(
            &bytes[offset..offset + size],
            true,
            0x0003_0000,
            cx,
            cy,
            LR_DEFAULTCOLOR,
        )
        .ok()
    }
}

fn create_window(
    options: WindowOptions,
    app: Box<dyn Application>,
    near: Option<HWND>,
) -> Result<(HWND, Rc<RefCell<AppWindow>>)> {
    let class_name = w!("CloudUIAppWindow");
    CLASS.ensure(|| WNDCLASSEXW {
        style: CS_DBLCLKS,
        lpfnWndProc: Some(wndproc),
        hInstance: module_handle(),
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
        lpszClassName: class_name,
        ..Default::default()
    })?;

    let shadow = options.shadow;
    let work = near.map_or_else(monitor::primary_work_area, monitor::work_area_of_window);
    let remembered = options
        .remember_position
        .as_deref()
        .and_then(crate::placement::restore);
    let target = options.position.or(remembered);
    // PerMonitorV2 下 `GetDpiForSystem()` 固定返回 96，不能拿来算首帧的客户区 / 阴影留白：
    // 窗口创建后按所在显示器的 DPI 渲染，两边留白差一拍就会让 `UpdateLayeredWindow` 每帧把窗口撑大。
    let dpi = target
        .and_then(|(x, y)| monitor::dpi_near(POINT { x, y }))
        .or_else(|| monitor::dpi_near_rect(work))
        .unwrap_or_else(|| unsafe { GetDpiForSystem() })
        .max(96);
    let scale = dpi as f32 / 96.0;
    let (initial_width, initial_height) = options.initial_size();
    let content_width = (initial_width * scale).round().max(1.0) as i32;
    let content_height = (initial_height * scale).round().max(1.0) as i32;
    let shadow_margin = if shadow {
        (Shadow::panel().margin() * scale).round() as i32
    } else {
        0
    };

    let mut ex_style = WS_EX_APPWINDOW | WS_EX_LAYERED;
    let mut window_style = WS_POPUP;
    if options.caption_height.is_some() {
        // 自绘标题栏要能最小化 / 最大化；系统标题栏和边框由自绘内容代替。
        if options.show_minimize {
            window_style |= WS_MINIMIZEBOX;
        }
        if options.show_maximize {
            window_style |= WS_MAXIMIZEBOX;
        }
    }
    if options.allow_resize {
        // `WS_THICKFRAME` 让系统认窗口可缩放；`WM_NCCALCSIZE` 把非客户区清零，
        // 所以不会出现系统边框，命中区由 `WM_NCHITTEST` 自己算。
        window_style |= WS_THICKFRAME;
    }
    if options.top_most {
        ex_style |= WS_EX_TOPMOST;
    }
    if options.no_activate {
        ex_style |= WS_EX_NOACTIVATE;
    }

    let width = (content_width + shadow_margin * 2).max(1);
    // 启用高度动画时先按 1 点客户区创建：窗口出现的第一帧就是一条线，再靠贴图长高。
    let animated = options.use_window_animation && content_height > 1;
    let initial_height = if animated { 1 } else { content_height };
    let height = (initial_height + shadow_margin * 2).max(1);
    let (x, y) = initial_window_origin(target, work, content_width, content_height, shadow_margin);

    let title = HSTRING::from(options.title.as_str());
    let hwnd = unsafe {
        CreateWindowExW(
            ex_style,
            class_name,
            PCWSTR(title.as_ptr()),
            window_style,
            x,
            y,
            width,
            height,
            None,
            None,
            Some(module_handle()),
            None,
        )?
    };

    let icons = apply_window_icon(hwnd, options.icon.as_ref());
    // 接收资源管理器 / 其它程序拖进来的文件；提权窗口也要放行这三条消息，否则高完整性下拖不进来。
    unsafe {
        DragAcceptFiles(hwnd, true);
    }
    for message in [WM_DROPFILES, WM_COPYDATA, 0x0049] {
        let _ = unsafe { ChangeWindowMessageFilterEx(hwnd, message, MSGFLT_ALLOW, None) };
    }

    let painter: SharedPainter = Rc::new(RefCell::new(None));
    Painter::configure(&painter, &options.render_settings);
    if let Some(painter) = painter.borrow_mut().as_mut() {
        painter.set_corner_radius(options.corner_radius);
    }
    let tray = options.tray.as_ref().and_then(|tray| {
        let tooltip = if tray.tooltip.is_empty() {
            options.title.as_str()
        } else {
            tray.tooltip.as_str()
        };
        match TrayIcon::new(hwnd, tooltip, tray) {
            Ok(icon) => Some(Rc::new(icon)),
            Err(error) => {
                tracing::warn!(%error, "托盘图标注册失败");
                None
            }
        }
    });
    let window = Rc::new(RefCell::new(AppWindow {
        app,
        painter,
        events: Vec::new(),
        user_events: Vec::new(),
        user_event_queue: Arc::new(Mutex::new(VecDeque::new())),
        dpi,
        minimum_size: options.minimum_size(),
        opacity: opacity_byte(options.opacity),
        use_window_animation: options.use_window_animation,
        close_fade_enabled: false,
        close_fade: None,
        window_animation: Duration::from_millis(u64::from(options.window_animation_time.max(1))),
        height_animation: None,
        timer_period_active: false,
        resting_height: content_height as f32,
        show_frame: None,
        regions: Vec::new(),
        pressed_region: None,
        shadow,
        shadow_margin,
        top_most: options.top_most,
        no_activate: options.no_activate,
        movable: options.movable,
        allow_resize: options.allow_resize,
        show_maximize: options.show_maximize,
        icons,
        resize_drag: None,
        caption_height: options.caption_height,
        remember_position: options.remember_position.clone(),
        pending_command: None,
        tray,
        mask: options.mask,
        mask_window: None,
        corner_radius: options.corner_radius,
        cursor: None,
        ime_commit_until: None,
        ime_caret: None,
        ime_disabled: false,
        saved_ime_context: HIMC::default(),
        ime_caret_applied: None,
        tsf: self_drawn_tsf(hwnd),
        self_drawn_focus: false,
        ime_key_eaten: false,
        caret_timer: false,
        last_pointer: None,
        scroll_targets: Vec::new(),
        scroll_animation: None,
        scroll_drag: None,
        slide_drag: None,
    }));
    window.borrow_mut().sync_mask(hwnd);
    if animated {
        {
            let mut window = window.borrow_mut();
            window.height_animation = Some(HeightAnimation {
                from: 1.0,
                to: content_height as f32,
                started: None,
                close_when_done: false,
            });
            window.enable_high_resolution_timer();
        }
        start_animation_timer();
    }
    Ok((hwnd, window))
}

/// 微软拼音的 TSF 组字在当前 Windows 上不工作（微软自带的 uiless 宿主也吃不到键），
/// 退回 IMM32 兼容层：组合串 / 候选窗 / 提交都由系统桥接。
const MICROSOFT_PINYIN_CLSID: windows::core::GUID =
    windows::core::GUID::from_u128(0x81D4E9C9_1D3B_41BC_9E6C_4B40BF79E35E);

/// 当前输入法是否应该走 IMM32（而不是 TSF 文本存储）。
fn ime_uses_imm32() -> bool {
    if std::env::var_os("CLOUDUI_NO_TSF").is_some() {
        return true;
    }
    crate::text_tsf::tsf::active_profile_clsid() == Some(MICROSOFT_PINYIN_CLSID)
}

/// 为自绘编辑框建 TSF 会话；失败只告警，退回 IMM32。
fn self_drawn_tsf(hwnd: HWND) -> Option<SelfDrawnTsf> {
    if ime_uses_imm32() {
        // 即使走 IMM32 也要监听输入法切换，切回云朵时才能立刻建 TSF。
        crate::text_tsf::tsf::watch_profile_changes();
        crate::text_tsf::debug_log(|| "当前输入法走 IMM32（跳过 TSF）".to_owned());
        return None;
    }
    let store = ComObject::new(crate::text_tsf::text_store::TextStore::new(hwnd));
    let store_unknown: windows::core::IUnknown = store.to_interface();
    match crate::text_tsf::tsf::TsfContext::create_document(hwnd, &store_unknown) {
        Ok(context) => {
            crate::text_tsf::debug_log(|| {
                format!(
                    "自绘编辑框 TSF 会话已创建 hwnd={} 当前输入法 {}",
                    hwnd.0 as isize,
                    crate::text_tsf::tsf::active_profile()
                )
            });
            Some(SelfDrawnTsf {
                context,
                _store: store,
            })
        }
        Err(error) => {
            tracing::warn!(%error, "自绘编辑框：TSF 初始化失败，退回 IMM32");
            None
        }
    }
}

/// 自绘编辑框的 TSF 会话；同时持有文本存储对象，保证上下文存活期间存储不被释放。
struct SelfDrawnTsf {
    context: crate::text_tsf::tsf::TsfContext,
    _store: ComObject<crate::text_tsf::text_store::TextStore>,
}

/// 手动拖拽缩放时命中的窗口边缘。
#[derive(Debug, Clone, Copy, Default)]
struct WindowResizeEdges {
    left: bool,
    right: bool,
    top: bool,
    bottom: bool,
}

/// 一次手动拖拽缩放的起始快照。
#[derive(Debug, Clone, Copy)]
struct WindowResizeDrag {
    edges: WindowResizeEdges,
    start_rect: RECT,
    start_pointer: POINT,
    cursor: CursorKind,
}

struct AppWindow {
    app: Box<dyn Application>,
    painter: SharedPainter,
    events: Vec<AppEvent>,
    /// 已经从后台队列搬进 UI 线程、等下一帧交给 `Application::update` 的事件。
    user_events: Vec<UserEvent>,
    /// 后台线程投递队列；`Dispatcher` 与窗口共享。
    user_event_queue: Arc<Mutex<VecDeque<UserEvent>>>,
    dpi: u32,
    /// 最小客户区尺寸（点）；哪一维没显式设置就用创建时的 `size`。
    minimum_size: (f32, f32),
    /// 当前窗口不透明度（0 - 255）；图层贴图时用。
    opacity: u8,
    /// 是否启用窗口高度动画。
    use_window_animation: bool,
    /// 关闭时是否由窗口壳做透明淡出（`Context::set_close_fade`）。
    close_fade_enabled: bool,
    /// 正在跑的关闭淡出；`None` = 不在淡出。
    close_fade: Option<CloseFade>,
    /// 高度动画时长（出现 / 收起共用）。
    window_animation: Duration,
    /// 正在跑的高度动画；`None` = 停在正常高度。
    height_animation: Option<HeightAnimation>,
    /// 是否已为本窗口的高度动画把系统定时器精度提到 1ms（需要配对恢复）。
    timer_period_active: bool,
    /// 没在动画时最后一帧的客户区高度（物理像素）；重新显示时作为动画目标。
    resting_height: f32,
    /// 动画用的预渲染整帧（含阴影留白）；动画开始前渲染一次，过程中只贴裁剪后的位图。
    show_frame: Option<ShowFrame>,
    regions: Vec<Region>,
    pressed_region: Option<String>,
    shadow: bool,
    shadow_margin: i32,
    top_most: bool,
    /// 是否不抢焦点（`WS_EX_NOACTIVATE` + `WM_MOUSEACTIVATE` 不激活）。
    no_activate: bool,
    /// 是否允许用户拖动窗口。
    movable: bool,
    /// 是否允许用户拖拽窗口边缘缩放。
    allow_resize: bool,
    /// 是否显示最大化 / 还原按钮；双击标题栏也按它决定是否最大化。
    show_maximize: bool,
    /// 窗口 / 任务栏图标句柄；窗口销毁时 `DestroyIcon`。
    icons: Vec<HICON>,
    /// 正在手动拖拽缩放窗口；`None` = 没有在缩放。
    resize_drag: Option<WindowResizeDrag>,
    caption_height: Option<f32>,
    /// 位置记忆文件；拖动结束 / 窗口销毁时写回。
    remember_position: Option<PathBuf>,
    pending_command: Option<WindowCommand>,
    tray: Option<Rc<TrayIcon>>,
    /// 当前蒙版配置；`None` 时蒙版窗保留但隐藏。
    mask: Option<WindowMask>,
    mask_window: Option<MaskWindow>,
    corner_radius: f32,
    /// 当前客户区鼠标指针；`None` = 箭头。
    cursor: Option<CursorKind>,
    /// IME 提交后短暂屏蔽 WM_CHAR / WM_IME_CHAR，避免重复插入。
    ime_commit_until: Option<Instant>,
    /// 自绘文本光标区域（窗口内容坐标），用于 IME 候选窗。
    ime_caret: Option<(f32, f32, f32, f32)>,
    /// 数字编辑框聚焦时禁用了窗口的输入法上下文；离开时要恢复。
    ime_disabled: bool,
    /// 禁用前的输入法上下文。
    saved_ime_context: HIMC,
    /// 上次真正写进 IME / 文本存储的光标位置与高度（屏幕坐标）。
    ime_caret_applied: Option<(i32, i32, i32)>,
    /// 自绘编辑框的 TSF 会话；创建失败时退回 IMM32。
    tsf: Option<SelfDrawnTsf>,
    /// 上一帧是否有自绘编辑框持有焦点（切换时把 TSF 文档焦点交给 / 收回）。
    self_drawn_focus: bool,
    /// 上一个按键是否被 TSF 吃掉；紧跟的 WM_CHAR 要屏蔽掉。
    ime_key_eaten: bool,
    /// 低频光标计时器是否已启动。
    caret_timer: bool,
    /// 上一次鼠标位置（内容坐标）；连续重复的 `WM_MOUSEMOVE` 不再触发重画。
    last_pointer: Option<(f32, f32)>,
    /// 当前帧的滚动条（绝对文档坐标）；窗口壳按它命中拖拽 / 滚轮。
    scroll_targets: Vec<ShellScrollTarget>,
    /// 滚轮平滑动画（可滚动页面 / 列表 / 多行编辑框）；同一时间只保留一条。
    scroll_animation: Option<ScrollAnimation>,
    /// 正在拖的滚动条：命中项（几何按下时快照）与抓住位置。
    scroll_drag: Option<ScrollDrag>,
    /// 正在拖的数值滑轨。
    slide_drag: Option<SlideDrag>,
}

/// 正在拖的数值滑轨：名字、滑块中心可移动的绝对 x 范围、按下时抓住的偏移、数值范围。
struct SlideDrag {
    name: String,
    left: f32,
    right: f32,
    grab: f32,
    minimum: i64,
    maximum: i64,
}

/// 把滑块中心 x 换成夹在 `minimum..=maximum` 之间的整数。
fn slide_rail_value(center_x: f32, left: f32, right: f32, minimum: i64, maximum: i64) -> i64 {
    let (minimum, maximum) = if minimum <= maximum {
        (minimum, maximum)
    } else {
        (maximum, minimum)
    };
    if right <= left || maximum == minimum {
        return minimum;
    }
    let fraction = ((center_x - left) / (right - left)).clamp(0.0, 1.0) as f64;
    let span = maximum as i128 - minimum as i128;
    let value = minimum as i128 + (span as f64 * fraction).round() as i128;
    value.clamp(minimum as i128, maximum as i128) as i64
}

/// 窗口壳里的一条可拖 / 可滚滚动条。
///
/// 几何与范围来自 `Document.scroll_targets`（列表盒 / 文本列表 / 可滚动页面），
/// 或多行编辑框宿主排版后的滚动范围；偏移写到 `target.handle`。
#[derive(Clone)]
struct ShellScrollTarget {
    target: ScrollTarget,
}

/// 滚轮平滑动画；按 ease-out 从 `from` 追到 `to`。
struct ScrollAnimation {
    target: ShellScrollTarget,
    from: f32,
    to: f32,
    started: Instant,
}

/// 窗口高度动画：客户区高度在 `from` 与 `to`（物理像素）之间按时间插值。
#[derive(Clone, Copy)]
struct HeightAnimation {
    from: f32,
    to: f32,
    /// `None` = 还没出第一帧；第一次贴图时开始计时，保证首个可见帧就是 `from`。
    started: Option<Instant>,
    /// 动画结束后销毁窗口（关闭前的收起）。
    close_when_done: bool,
}

/// 关闭时的透明淡出：从当前不透明度线性到 0，结束后销毁窗口。
#[derive(Clone, Copy)]
struct CloseFade {
    started: Instant,
    from: f32,
}

/// 动画用的预渲染帧：动画开始前按目标高度渲染一次，之后每帧从里面裁一段贴出去。
struct ShowFrame {
    /// 预渲染的整帧（含四周阴影留白，预乘 RGBA）。
    pixmap: cloud_ui_render::Pixmap,
    /// 预渲染时的客户区高度（物理像素）。
    content_height: u32,
}

impl HeightAnimation {
    fn progress(&self, duration: Duration) -> f32 {
        let Some(started) = self.started else {
            return 0.0;
        };
        let total = duration.as_secs_f32().max(f32::EPSILON);
        (started.elapsed().as_secs_f32() / total).clamp(0.0, 1.0)
    }

    fn height(&self, duration: Duration) -> f32 {
        let t = self.progress(duration);
        let eased = if self.to > self.from {
            ease_out_cubic(t)
        } else {
            ease_in_out_cubic(t)
        };
        self.from + (self.to - self.from) * eased
    }
}

fn ease_out_cubic(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

fn ease_in_out_cubic(t: f32) -> f32 {
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

impl ShellScrollTarget {
    fn from_document(target: ScrollTarget) -> Self {
        Self { target }
    }

    fn smooth(&self) -> bool {
        self.target.smooth
    }

    fn axis(&self) -> ScrollAxis {
        self.target.axis
    }

    fn contains(&self, x: f32, y: f32) -> bool {
        self.target.contains(x, y)
    }

    fn hits_track(&self, x: f32, y: f32) -> bool {
        self.target.hits_track(x, y)
    }

    fn grab(&self, x: f32, y: f32) -> f32 {
        self.target.grab(x, y)
    }

    fn offset_for(&self, x: f32, y: f32, grab: f32) -> f32 {
        self.target.offset_for(x, y, grab)
    }

    /// 写入偏移。
    fn set_offset(&self, offset: f32) {
        self.target.handle.set(offset.clamp(0.0, self.target.max));
    }

    /// 滚轮一格后的偏移；`delta` 正数向上滚。
    fn wheel_offset(&self, delta: f32) -> f32 {
        (self.target.handle.get() - delta * self.target.step).clamp(0.0, self.target.max)
    }
}

/// 指针下同方向的滚动目标里取**面积最小**的（最内层）那个。
///
/// 内层控件自带垂直滚动条、或指针正压在它的滚动条上时，滚轮先交给内层控件；
/// 指针落在内层控件之外时才轮到外层可滚动页面。同面积（完全重叠）时后登记
/// （绘制更靠上）的目标优先，所以调用方传反向迭代器。
fn innermost_scroll_target<'a>(
    targets: impl DoubleEndedIterator<Item = &'a ScrollTarget>,
    x: f32,
    y: f32,
    axis: ScrollAxis,
) -> Option<&'a ScrollTarget> {
    targets
        .filter(|target| target.axis == axis && (target.contains(x, y) || target.hits_track(x, y)))
        .min_by(|a, b| wheel_area(a).total_cmp(&wheel_area(b)))
}

/// 控件的可滚区域面积；面积越小越靠内。
fn wheel_area(target: &ScrollTarget) -> f32 {
    let (_, _, width, height) = target.area;
    (width * height).max(0.0)
}

/// 一次滚动条拖拽：几何用按下时的快照，指针移动只换偏移。
struct ScrollDrag {
    target: ShellScrollTarget,
    grab: f32,
}

impl Drop for AppWindow {
    fn drop(&mut self) {
        self.disable_high_resolution_timer();
        for icon in self.icons.drain(..) {
            unsafe {
                let _ = DestroyIcon(icon);
            }
        }
    }
}

impl AppWindow {
    fn push(&mut self, hwnd: HWND, event: AppEvent) {
        self.events.push(event);
        self.redraw(hwnd);
    }

    /// 把当前可见界面左上角写进位置记忆文件；最大化 / 最小化时保留上次的正常位置。
    fn remember_position(&self, hwnd: HWND) {
        let Some(path) = self.remember_position.as_deref() else {
            return;
        };
        if unsafe { IsZoomed(hwnd).as_bool() || IsIconic(hwnd).as_bool() } {
            return;
        }
        let mut rect = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
            return;
        }
        let margin = self.shadow_margin;
        if let Err(error) = crate::placement::save(path, (rect.left + margin, rect.top + margin)) {
            tracing::warn!(%error, path = %path.display(), "写入窗口位置记忆失败");
        }
    }

    /// 把后台队列搬进本帧的 `user_events`；仍然在 UI 线程执行。
    fn drain_user_events(&mut self) {
        let mut queue = self.user_event_queue.lock().expect("用户事件队列锁被污染");
        while let Some(event) = queue.pop_front() {
            self.user_events.push(event);
        }
    }

    fn dispatcher(&self, hwnd: HWND) -> Dispatcher {
        Dispatcher {
            window: WindowId(hwnd.0 as isize),
            queue: Arc::downgrade(&self.user_event_queue),
        }
    }

    /// 输入法切换后重新选择后端（TSF 文本存储 / IMM32 兼容层）。
    fn sync_ime_backend(&mut self, hwnd: HWND) {
        let want_tsf = !ime_uses_imm32() && !self.ime_disabled;
        if want_tsf == self.tsf.is_some() {
            return;
        }
        if want_tsf {
            self.tsf = self_drawn_tsf(hwnd);
        } else {
            self.tsf = None;
        }
        self.self_drawn_focus = false;
        self.ime_caret_applied = None;
        crate::text_tsf::debug_log(|| format!("IME 后端切换：TSF={want_tsf}"));
        self.redraw(hwnd);
    }

    /// 把文本存储里输入法做过的修改转成应用事件。
    fn drain_tsf_events(&mut self, hwnd: HWND) {
        // 对话框输入期间事件归对话框，主窗口不要抢。
        if crate::text_tsf::is_blocked() {
            return;
        }
        let events = crate::text_tsf::take_events();
        for event in events {
            match event {
                crate::text_tsf::StoreEvent::Edited {
                    name: Some(name),
                    text,
                    anchor,
                    caret,
                } => {
                    crate::text_tsf::debug_log(|| {
                        format!("TSF 文本改动：{name} {anchor}/{caret} {text:?}")
                    });
                    self.push(
                        hwnd,
                        AppEvent::ImeStore {
                            name,
                            text,
                            anchor,
                            caret,
                        },
                    );
                }
                crate::text_tsf::StoreEvent::Selection {
                    name: Some(name),
                    anchor,
                    caret,
                } => {
                    crate::text_tsf::debug_log(|| format!("TSF 选区改动：{name} {anchor}/{caret}"));
                    self.push(
                        hwnd,
                        AppEvent::ImeSelection {
                            name,
                            anchor,
                            caret,
                        },
                    );
                }
                crate::text_tsf::StoreEvent::Edited {
                    name: None, text, ..
                } => {
                    crate::text_tsf::debug_log(|| {
                        format!("TSF 文本改动没有焦点控件，丢弃 {text:?}")
                    });
                }
                _ => {}
            }
        }
    }

    /// 重画一帧；滚动条拖拽只改共享句柄，不往应用派鼠标事件。
    fn redraw(&self, hwnd: HWND) {
        unsafe {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }

    /// 自绘标题栏右上角的三个按钮由窗口壳直接执行，不再派给应用。
    fn title_bar_action(&mut self, hwnd: HWND, name: &str) -> bool {
        let Some(command) = window_command_for_action(name) else {
            return false;
        };
        self.pending_command = Some(command);
        self.redraw(hwnd);
        true
    }

    /// 指针落在哪条滚动条的轨道上（从后往前找，和命中测试顺序一致）。
    fn scroll_target_at(&self, x: f32, y: f32) -> Option<ShellScrollTarget> {
        self.scroll_targets
            .iter()
            .rev()
            .find(|target| target.contains(x, y) && target.hits_track(x, y))
            .cloned()
    }

    /// 指针落在按钮滑轨的项目上时返回控件名；滚轮优先交给它。
    fn button_slide_rail_at(&self, x: f32, y: f32) -> Option<String> {
        self.regions
            .iter()
            .rev()
            .filter(|region| region.contains(x, y))
            .find_map(|region| {
                region
                    .handlers
                    .iter()
                    .find(|(event, _)| event == "button_slide_rail_wheel")
                    .map(|(_, name)| name.clone())
            })
    }

    /// 指针压在列表 / 可滚动页面 / 多行编辑框上就返回它。
    ///
    /// 指针下嵌套多层的滚动控件（如 `scrollable_page` 里的 `text_box`）时，
    /// 取**面积最小**的那个：内层控件自带垂直滚动条、或指针正压在它的滚动条上，
    /// 滚轮就先交给内层控件，外层页面不再抢。
    ///
    /// `Shift+滚轮` 优先找横向目标；没有横向可滚时退回纵向，纵向目标也能正常滚。
    fn scroll_target_for_wheel(
        &self,
        x: f32,
        y: f32,
        axis: ScrollAxis,
    ) -> Option<ShellScrollTarget> {
        let find = |axis| {
            innermost_scroll_target(
                self.scroll_targets
                    .iter()
                    .rev()
                    .map(|target| &target.target),
                x,
                y,
                axis,
            )
            .cloned()
            .map(ShellScrollTarget::from_document)
        };
        find(axis).or_else(|| find(ScrollAxis::Vertical))
    }

    /// 开始 / 延长滚轮动画；同一目标连续滚轮会把终点继续外推。
    fn start_scroll_animation(&mut self, target: ShellScrollTarget, delta: f32) {
        let current = target.target.handle.get();
        let base = self
            .scroll_animation
            .as_ref()
            .filter(|animation| animation.target.target.name == target.target.name)
            .map_or(current, |animation| animation.to);
        let to = (base - delta * target.target.step).clamp(0.0, target.target.max);
        self.scroll_animation = Some(ScrollAnimation {
            target,
            from: current,
            to,
            started: Instant::now(),
        });
    }

    /// 推进滚轮动画；下一帧由 16ms 动画计时器继续。
    fn advance_scroll_animation(&mut self) {
        let done = if let Some(animation) = self.scroll_animation.as_mut() {
            let t = (animation.started.elapsed().as_secs_f32() / SCROLL_ANIMATION.as_secs_f32())
                .min(1.0);
            let value = animation.from + (animation.to - animation.from) * ease_out(t);
            animation.target.set_offset(value);
            t >= 1.0
        } else {
            false
        };
        if done {
            self.scroll_animation = None;
        }
    }

    fn paint(&mut self, hwnd: HWND) {
        // 动画帧：第一次先预渲染目标整帧，之后每帧只从缓存里裁一段贴出去，不再重排 / 重绘。
        // 最大化时不做这层缓存（内容跟着窗口走，照常逐帧绘制）。
        if self.height_animation.is_some() && self.show_frame.is_some() && !is_zoomed(hwnd) {
            self.present_animation_frame(hwnd);
            return;
        }
        // 第一帧贴图才开始给出现动画计时，保证首个可见帧的高度就是 1 点。
        if let Some(animation) = &mut self.height_animation
            && animation.started.is_none()
        {
            animation.started = Some(Instant::now());
        }
        let mut rect = RECT::default();
        unsafe {
            let _ = GetClientRect(hwnd, &mut rect);
        }
        let margin = self.margin(hwnd);
        let zoomed = is_zoomed(hwnd);
        let width = ((rect.right - rect.left) - margin * 2).max(1);
        // 动画第一帧按动画的目标高度排版并预渲染整帧；贴图时再按当前高度裁剪。
        let height = self
            .animation_render_height(hwnd)
            .map(|value| value.round() as i32)
            .or_else(|| self.animated_height(hwnd).map(|value| value.round() as i32))
            .unwrap_or_else(|| ((rect.bottom - rect.top) - margin * 2).max(1));
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        let scale = dpi as f32 / 96.0;
        let mut ctx = Context {
            events: std::mem::take(&mut self.events),
            user_events: std::mem::take(&mut self.user_events),
            dispatcher: self.dispatcher(hwnd),
            size: (width as f32 / scale, height as f32 / scale),
            dpi,
            hwnd,
            regions: self.regions.clone(),
            margin,
            close: Cell::new(false),
            command: Cell::new(None),
            mask: Cell::new(self.mask),
            cursor: Cell::new(self.cursor),
            opacity: Cell::new(None),
            close_fade: Cell::new(false),
            redraw_after: Cell::new(None),
            ime_caret: Cell::new(None),
            ime_disabled: Cell::new(false),
            painter: self.painter.clone(),
        };
        let followers = self
            .mask_window
            .as_ref()
            .map(|window| window.hwnd())
            .into_iter()
            .collect::<Vec<_>>();
        let current = crate::current::enter(hwnd, self.painter.clone(), followers);
        self.app.update(&mut ctx);
        let document = self.app.view(&ctx);
        // 这一帧的滚动条几何交给窗口壳，鼠标拖拽 / 滚轮直接用。
        self.scroll_targets = document
            .scroll_targets
            .iter()
            .cloned()
            .map(ShellScrollTarget::from_document)
            .collect();
        drop(current);
        if ctx.close.get() {
            self.pending_command = Some(WindowCommand::Close);
        }
        if let Some(command) = ctx.command.get() {
            self.pending_command = Some(command);
        }
        self.regions = document.regions.clone();
        self.mask = ctx.mask.get();
        self.cursor = ctx.cursor.get();
        if let Some(opacity) = ctx.opacity.get() {
            self.opacity = opacity_byte(opacity);
        }
        self.close_fade_enabled = ctx.close_fade.get();
        self.ime_caret = ctx.ime_caret.get();
        // 输入法可能在上一次按键之后才异步写文本存储；每帧都收一次。
        self.drain_tsf_events(hwnd);
        self.apply_ime_caret(hwnd);
        self.apply_ime_disabled(hwnd, ctx.ime_disabled.get());
        {
            if crate::text_tsf::tsf::take_profile_changed() {
                self.sync_ime_backend(hwnd);
            }
            let has_focus = self.ime_caret.is_some();
            if has_focus && !self.self_drawn_focus {
                // 编辑框刚拿到焦点：输入法可能已经换了，重新选后端。
                self.sync_ime_backend(hwnd);
            }
            if has_focus != self.self_drawn_focus {
                self.self_drawn_focus = has_focus;
                crate::text_tsf::debug_log(|| format!("TSF 焦点切换：自绘编辑框焦点 {has_focus}"));
                if let Some(tsf) = &self.tsf {
                    if has_focus {
                        tsf.context.focus();
                    } else {
                        tsf.context.blur();
                    }
                }
            }
        }
        self.apply_cursor();
        self.schedule_caret_timer(hwnd, ctx.redraw_after.get());
        self.sync_mask(hwnd);
        // 窗口高度动画期间不画阴影：留白照旧（窗口几何不变），动画结束后的那一帧再画。
        let shadow = (self.shadow && !zoomed).then(|| {
            if self.height_animation.is_some() {
                Shadow::invisible()
            } else {
                Shadow::panel()
            }
        });
        if let Some(rendered) = self.painter.borrow_mut().as_mut().and_then(|painter| {
            painter.render_document_with(&document, dpi, shadow.as_ref(), false)
        }) {
            if self.height_animation.is_some() && !zoomed {
                self.show_frame = Some(ShowFrame {
                    pixmap: rendered.rendered.pixmap,
                    content_height: height.max(1) as u32,
                });
                self.present_animation_frame(hwnd);
            } else {
                let mut window_rect = RECT::default();
                unsafe {
                    let _ = GetWindowRect(hwnd, &mut window_rect);
                }
                // 位图已经包含阴影白边，`UpdateLayeredWindow` 的目标点是窗口左上角；
                // 传内容区坐标会每帧把窗口往右下挪一个白边宽度。
                let position = (window_rect.left, window_rect.top);
                if let Err(error) =
                    layered::present(hwnd, &rendered.rendered.pixmap, position, self.opacity)
                {
                    tracing::warn!(%error, "无边框窗口贴图失败");
                }
            }
        }
        if document.animating || self.scroll_animation.is_some() {
            unsafe {
                let _ = SetTimer(Some(hwnd), ANIMATION_TIMER_ID, 16, None);
            }
        } else {
            unsafe {
                let _ = KillTimer(Some(hwnd), ANIMATION_TIMER_ID);
            }
        }
    }

    /// 内容区四周的留白：无边框阴影边；最大化时去掉，内容贴满窗口。
    fn margin(&self, hwnd: HWND) -> i32 {
        if !is_zoomed(hwnd) {
            self.shadow_margin
        } else {
            0
        }
    }

    /// 当前客户区高度（物理像素，不含阴影留白）。
    fn client_height(&self, hwnd: HWND) -> f32 {
        let mut rect = RECT::default();
        unsafe {
            let _ = GetClientRect(hwnd, &mut rect);
        }
        ((rect.bottom - rect.top) - self.margin(hwnd) * 2).max(1) as f32
    }

    /// 这一帧要用的客户区高度（物理像素）：动画中按时间插值，否则用窗口当前高度。
    fn animated_height(&self, hwnd: HWND) -> Option<f32> {
        self.height_animation
            .filter(|_| !is_zoomed(hwnd))
            .map(|animation| animation.height(self.window_animation).max(1.0))
    }

    /// 动画预渲染用的高度：展开取目标高度，收起取起始高度。
    fn animation_render_height(&self, hwnd: HWND) -> Option<f32> {
        let animation = self.height_animation?;
        if is_zoomed(hwnd) {
            return None;
        }
        Some(if animation.close_when_done {
            animation.from
        } else {
            animation.to
        })
    }

    /// 从预渲染帧里按当前动画高度裁出顶部一段贴出去；动画期间不再重排 / 重绘。
    fn present_animation_frame(&self, hwnd: HWND) {
        let Some(frame) = &self.show_frame else {
            return;
        };
        let Some(current) = self.animated_height(hwnd) else {
            return;
        };
        let margin = self.margin(hwnd).max(0) as u32;
        let content = (current.round().max(1.0) as u32).min(frame.content_height);
        let width = frame.pixmap.width();
        let total = frame.pixmap.height();
        let crop_height = (content + margin * 2).min(total);
        let stride = width as usize * 4;
        let source = frame.pixmap.data();
        let Some(mut crop) = cloud_ui_render::Pixmap::new(width, crop_height) else {
            return;
        };
        let target = crop.data_mut();
        let top = (margin as usize).min(crop_height as usize);
        // 顶部阴影直接照搬。
        target[..stride * top].copy_from_slice(&source[..stride * top]);
        // 内容：取缓存帧顶部 `content` 行。
        let rows = (crop_height as usize - top).min(content as usize);
        let content_end = stride * (top + rows);
        target[stride * top..content_end].copy_from_slice(&source[stride * top..content_end]);
        // 底部阴影借缓存帧最后 `margin` 行，避免动画中窗口下沿没有阴影。
        let bottom = crop_height as usize - top - rows;
        if bottom > 0 {
            let from = source.len() - stride * bottom;
            target[content_end..content_end + stride * bottom].copy_from_slice(&source[from..]);
        }
        let mut rect = RECT::default();
        unsafe {
            let _ = GetWindowRect(hwnd, &mut rect);
        }
        if let Err(error) = layered::present(hwnd, &crop, (rect.left, rect.top), self.opacity) {
            tracing::warn!(%error, "无边框窗口动画贴图失败");
        }
    }

    /// 开始出现动画：客户区高度从 1 点长到上次停留的高度。
    fn begin_show_animation(&mut self, hwnd: HWND) {
        if !self.use_window_animation {
            return;
        }
        let to = self.resting_height.max(1.0);
        if to <= 1.0 {
            return;
        }
        self.show_frame = None;
        // 重新显示前先把窗口压到 1，旧贴图不会整窗闪一下。
        let margin = self.margin(hwnd);
        let mut rect = RECT::default();
        unsafe {
            let _ = GetWindowRect(hwnd, &mut rect);
        }
        let width = (rect.right - rect.left).max(1);
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                width,
                1 + margin * 2,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        self.height_animation = Some(HeightAnimation {
            from: 1.0,
            to,
            started: None,
            close_when_done: false,
        });
        self.arm_animation_timer();
    }

    /// 开始收起动画；返回 true 表示窗口先不销毁，等动画结束再关。
    fn begin_close_animation(&mut self, hwnd: HWND) -> bool {
        if !self.use_window_animation || !unsafe { IsWindowVisible(hwnd) }.as_bool() {
            return false;
        }
        let current = self
            .animated_height(hwnd)
            .unwrap_or_else(|| self.client_height(hwnd));
        if current <= 1.5 {
            return false;
        }
        self.height_animation = Some(HeightAnimation {
            from: current,
            to: 1.0,
            started: Some(Instant::now()),
            close_when_done: true,
        });
        self.arm_animation_timer();
        true
    }

    /// 开始关闭淡出；返回 true 表示窗口先不销毁，等透明淡出结束再关。
    fn begin_close_fade(&mut self, hwnd: HWND) -> bool {
        if !self.close_fade_enabled || !unsafe { IsWindowVisible(hwnd) }.as_bool() {
            return false;
        }
        if self.close_fade.is_some() {
            return true;
        }
        if self.opacity == 0 {
            return false;
        }
        // 关闭优先走淡出：正在播放的出现动画直接收掉，避免高度和透明度一起动。
        self.height_animation = None;
        self.show_frame = None;
        self.close_fade = Some(CloseFade {
            started: Instant::now(),
            from: f32::from(self.opacity) / 255.0,
        });
        self.arm_animation_timer();
        true
    }

    /// 推进关闭淡出；返回 true 表示淡出结束、可以销毁窗口。
    fn advance_close_fade(&mut self, hwnd: HWND) -> bool {
        let Some(fade) = self.close_fade else {
            self.disable_high_resolution_timer();
            return false;
        };
        let t = (fade.started.elapsed().as_secs_f32() / CLOSE_FADE.as_secs_f32()).min(1.0);
        self.opacity = opacity_byte(fade.from * (1.0 - t));
        self.redraw(hwnd);
        if t < 1.0 {
            return false;
        }
        self.close_fade = None;
        self.disable_high_resolution_timer();
        true
    }

    fn arm_animation_timer(&mut self) {
        self.enable_high_resolution_timer();
        start_animation_timer();
    }

    /// 高度动画期间把系统定时器精度提到 1ms；动画结束或窗口销毁时配对恢复。
    ///
    /// 默认精度约 15.6ms，13ms 的定时器会被推迟到 31.2ms，动画看起来像 30fps。
    fn enable_high_resolution_timer(&mut self) {
        if self.timer_period_active {
            return;
        }
        unsafe {
            let _ = timeBeginPeriod(1);
        }
        self.timer_period_active = true;
    }

    fn disable_high_resolution_timer(&mut self) {
        if !self.timer_period_active {
            return;
        }
        unsafe {
            let _ = timeEndPeriod(1);
        }
        self.timer_period_active = false;
    }

    /// 推进高度动画一帧；返回 true 表示动画播完、该销毁窗口了。
    fn advance_height_animation(&mut self, hwnd: HWND) -> bool {
        let Some(animation) = self.height_animation else {
            self.disable_high_resolution_timer();
            return false;
        };
        if animation.progress(self.window_animation) < 1.0 {
            self.redraw(hwnd);
            return false;
        }
        self.disable_high_resolution_timer();
        self.height_animation = None;
        self.show_frame = None;
        if !animation.close_when_done {
            self.redraw(hwnd);
        }
        animation.close_when_done
    }

    /// 数字编辑框聚焦时禁用窗口的输入法上下文；离开时恢复。
    fn apply_ime_disabled(&mut self, hwnd: HWND, disabled: bool) {
        if disabled == self.ime_disabled {
            return;
        }
        self.ime_disabled = disabled;
        if disabled {
            // 数字框不接输入法：把 TSF 文档也收掉，否则输入法仍会把键写进文本存储。
            self.tsf = None;
        }
        unsafe {
            if disabled {
                self.saved_ime_context = ImmAssociateContext(hwnd, HIMC::default());
                crate::text_tsf::debug_log(|| {
                    format!(
                        "禁用输入法上下文，保存的 HIMC 有效：{}",
                        !self.saved_ime_context.is_invalid()
                    )
                });
            } else {
                let previous = self.saved_ime_context;
                self.saved_ime_context = HIMC::default();
                crate::text_tsf::debug_log(|| "恢复输入法上下文".to_owned());
                if previous.is_invalid() {
                    let context = ImmCreateContext();
                    if !context.is_invalid() {
                        let _ = ImmAssociateContext(hwnd, context);
                    }
                } else {
                    let _ = ImmAssociateContext(hwnd, previous);
                }
            }
        }
        if !disabled {
            // 离开数字框后按当前输入法重新建 TSF 会话。
            self.sync_ime_backend(hwnd);
        }
    }

    /// 让蒙版窗跟住内容区、可见性和层级；主窗口隐藏 / 最小化时一起收起。
    /// 把 IME 组合窗 / 候选窗定位到自绘光标。
    fn apply_ime_caret(&mut self, hwnd: HWND) {
        // 对话框输入期间由对话框写光标矩形，主窗口不要覆盖。
        if crate::text_tsf::is_blocked() {
            return;
        }
        let Some((x, y, _width, height)) = self.ime_caret else {
            return;
        };
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        let scale = dpi as f32 / 96.0;
        let margin = self.margin(hwnd);
        let caret_height = (height * scale).round().max(1.0) as i32;
        let point = POINT {
            x: margin + (x * scale).round() as i32,
            y: margin + ((y + height) * scale).round() as i32,
        };
        let mut screen = point;
        unsafe {
            let _ = ClientToScreen(hwnd, &mut screen);
        }
        let mut client_origin = POINT { x: 0, y: 0 };
        unsafe {
            let _ = ClientToScreen(hwnd, &mut client_origin);
        }
        crate::text_tsf::set_transform(scale, margin, (client_origin.x, client_origin.y));
        let screen_rect = RECT {
            left: screen.x,
            top: screen.y,
            right: screen.x + 1,
            bottom: screen.y + caret_height,
        };
        // 缓存用屏幕坐标：窗口移动后同一客户区位置也要重新上报。
        if self.ime_caret_applied == Some((screen_rect.left, screen_rect.top, screen_rect.bottom)) {
            return;
        }
        self.ime_caret_applied = Some((screen_rect.left, screen_rect.top, screen_rect.bottom));
        crate::text_tsf::debug_log(|| {
            format!(
                "apply_ime_caret：内容 ({x:.1},{y:.1}) 高 {height:.1} dpi {dpi} margin {margin} → 客户 ({},{}) 屏幕 l/t/b ({},{},{})",
                point.x, point.y, screen_rect.left, screen_rect.top, screen_rect.bottom,
            )
        });
        // 旧式 IME 用隐藏系统光标 / 组合窗定位；TSF 输入法读文本存储的 `GetTextExt`。
        unsafe {
            let _ = CreateCaret(hwnd, None, 1, caret_height);
            let _ = SetCaretPos(point.x, point.y);
            let _ = HideCaret(Some(hwnd));
        }
        crate::text_tsf::set_caret_rect(screen_rect);
        // IME 收到布局 / 选区变化后会重新调 `GetTextExt`，候选窗跟着自绘光标走。
        if let Some(tsf) = &self.tsf {
            tsf._store.notify_layout();
            tsf._store.notify_selection();
        }
        let himc = unsafe { ImmGetContext(hwnd) };
        if himc.is_invalid() {
            return;
        }
        let composition = COMPOSITIONFORM {
            dwStyle: CFS_POINT,
            ptCurrentPos: point,
            rcArea: RECT::default(),
        };
        // CANDIDATEFORM 的坐标同样是**相对窗口客户区**，不是屏幕坐标；
        // 传屏幕坐标会把候选窗推到窗口原点再往下偏移（窗口靠右下时被夹到屏幕底边）。
        let candidate = CANDIDATEFORM {
            dwIndex: 0,
            dwStyle: CFS_CANDIDATEPOS,
            ptCurrentPos: point,
            rcArea: RECT::default(),
        };
        unsafe {
            let _ = ImmSetCompositionWindow(himc, &composition);
            let _ = ImmSetCandidateWindow(himc, &candidate);
            let _ = ImmReleaseContext(hwnd, himc);
        }
    }

    /// 按延迟重绘请求启动 / 停止低频计时器。
    fn schedule_caret_timer(&mut self, hwnd: HWND, delay: Option<Duration>) {
        unsafe {
            match delay {
                Some(delay) if !self.caret_timer => {
                    let millis = delay.as_millis().clamp(16, u32::MAX as u128) as u32;
                    let _ = SetTimer(Some(hwnd), CARET_TIMER_ID, millis, None);
                    self.caret_timer = true;
                }
                None if self.caret_timer => {
                    let _ = KillTimer(Some(hwnd), CARET_TIMER_ID);
                    self.caret_timer = false;
                }
                _ => {}
            }
        }
    }

    fn apply_cursor(&self) {
        if let Some(drag) = &self.resize_drag {
            set_system_cursor(drag.cursor);
        } else {
            set_system_cursor(self.cursor.unwrap_or_default());
        }
    }

    fn sync_mask(&mut self, hwnd: HWND) {
        let Some(mask) = self.mask else {
            if let Some(window) = &self.mask_window {
                window.show(false);
            }
            return;
        };
        if mask.color.a == 0 {
            if let Some(window) = &self.mask_window {
                window.show(false);
            }
            return;
        }
        if self.mask_window.is_none() {
            match MaskWindow::new(hwnd, self.top_most, mask.color) {
                Ok(window) => self.mask_window = Some(window),
                Err(error) => {
                    tracing::warn!(%error, "窗口蒙版创建失败");
                    self.mask = None;
                    return;
                }
            }
        }
        let mut client = RECT::default();
        unsafe {
            let _ = GetClientRect(hwnd, &mut client);
        }
        let margin = self.margin(hwnd);
        let width = (client.right - client.left - margin * 2).max(1);
        let height = (client.bottom - client.top - margin * 2).max(1);
        let mut origin = POINT {
            x: margin,
            y: margin,
        };
        unsafe {
            let _ = ClientToScreen(hwnd, &mut origin);
        }
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        let radius = if !is_zoomed(hwnd) {
            (self.corner_radius * dpi as f32 / 96.0).max(0.0)
        } else {
            0.0
        };
        let visible = unsafe { IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() };
        let Some(window) = self.mask_window.as_mut() else {
            return;
        };
        window.set_color(mask.color);
        window.set_bounds(origin.x, origin.y, width, height, radius);
        window.show(visible);
        if visible {
            window.raise(self.top_most);
        }
    }

    /// 主窗口隐藏 / 最小化时，把不会自动跟着收起的顶层窗口（蒙版）一起藏掉。
    fn hide_owned(&mut self) {
        if let Some(mask) = &self.mask_window {
            mask.show(false);
        }
    }

    /// 窗口隐藏 / 最小化时走一遍事件处理，不渲染；托盘菜单里的显示 / 退出靠它生效。
    fn pump(&mut self, hwnd: HWND) {
        let mut rect = RECT::default();
        unsafe {
            let _ = GetClientRect(hwnd, &mut rect);
        }
        let margin = self.margin(hwnd);
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        let scale = dpi as f32 / 96.0;
        let mut ctx = Context {
            events: std::mem::take(&mut self.events),
            user_events: std::mem::take(&mut self.user_events),
            dispatcher: self.dispatcher(hwnd),
            size: (
                ((rect.right - rect.left) - margin * 2).max(1) as f32 / scale,
                ((rect.bottom - rect.top) - margin * 2).max(1) as f32 / scale,
            ),
            dpi,
            hwnd,
            regions: self.regions.clone(),
            margin,
            close: Cell::new(false),
            command: Cell::new(None),
            mask: Cell::new(self.mask),
            cursor: Cell::new(self.cursor),
            opacity: Cell::new(None),
            close_fade: Cell::new(false),
            redraw_after: Cell::new(None),
            ime_caret: Cell::new(None),
            ime_disabled: Cell::new(false),
            painter: self.painter.clone(),
        };
        let followers = self
            .mask_window
            .as_ref()
            .map(|window| window.hwnd())
            .into_iter()
            .collect::<Vec<_>>();
        let current = crate::current::enter(hwnd, self.painter.clone(), followers);
        self.app.update(&mut ctx);
        drop(current);
        if ctx.close.get() {
            self.pending_command = Some(WindowCommand::Close);
        }
        if let Some(command) = ctx.command.get() {
            self.pending_command = Some(command);
        }
        self.mask = ctx.mask.get();
        self.cursor = ctx.cursor.get();
        if let Some(opacity) = ctx.opacity.get() {
            self.opacity = opacity_byte(opacity);
        }
        self.close_fade_enabled = ctx.close_fade.get();
        self.ime_caret = ctx.ime_caret.get();
        self.apply_ime_caret(hwnd);
        self.apply_cursor();
        self.schedule_caret_timer(hwnd, ctx.redraw_after.get());
        self.sync_mask(hwnd);
    }

    fn set_dpi(&mut self, hwnd: HWND, dpi: u32) {
        self.dpi = dpi;
        self.shadow_margin = if self.shadow {
            (Shadow::panel().margin() * dpi as f32 / 96.0).round() as i32
        } else {
            0
        };
        SHADOW_MARGINS.with(|margins| {
            margins
                .borrow_mut()
                .insert(hwnd.0 as isize, self.shadow_margin);
        });
        let mut rect = RECT::default();
        unsafe {
            let _ = GetClientRect(hwnd, &mut rect);
        }
        let scale = dpi as f32 / 96.0;
        let margin = self.margin(hwnd);
        self.push(
            hwnd,
            AppEvent::Resized {
                width: (rect.right - margin * 2) as f32 / scale,
                height: (rect.bottom - margin * 2) as f32 / scale,
            },
        );
        self.sync_mask(hwnd);
    }

    fn min_track_size(&self) -> (i32, i32) {
        let (width, height) = self.minimum_size;
        let scale = self.dpi as f32 / 96.0;
        // 无边框窗口的阴影白边也算进窗口矩形里，不然「最小客户区」会少一圈。
        let margin = self.shadow_margin * 2;
        (
            (width * scale).round() as i32 + margin,
            (height * scale).round() as i32 + margin,
        )
    }
}

unsafe extern "system" fn wndproc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // 窗口高度动画期间所有控件暂时屏蔽：鼠标 / 键盘 / IME / 光标都不响应。
    if blocks_input(hwnd, message) {
        return LRESULT(0);
    }
    match message {
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            let _hdc = unsafe { BeginPaint(hwnd, &mut paint) };
            let mut command = None;
            with_window(hwnd, |window| {
                window.paint(hwnd);
                command = window.pending_command.take();
            });
            unsafe {
                let _ = EndPaint(hwnd, &paint);
            }
            if let Some(command) = command {
                apply_window_command(hwnd, command);
            }
            flush_pending_show();
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_TIMER if wparam.0 == ANIMATION_TIMER_ID => {
            with_window(hwnd, |window| {
                window.advance_scroll_animation();
                window.redraw(hwnd);
            });
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == CARET_TIMER_ID => {
            with_window(hwnd, |window| window.redraw(hwnd));
            LRESULT(0)
        }
        WM_DROPFILES => {
            let hdrop = HDROP(wparam.0 as *mut core::ffi::c_void);
            let mut point = POINT::default();
            let has_point = unsafe { DragQueryPoint(hdrop, &mut point).as_bool() };
            let count = unsafe { DragQueryFileW(hdrop, u32::MAX, None) };
            let mut paths = Vec::with_capacity(count as usize);
            for index in 0..count {
                let length = unsafe { DragQueryFileW(hdrop, index, None) };
                if length == 0 {
                    continue;
                }
                let mut buffer = vec![0u16; length as usize + 1];
                let written = unsafe { DragQueryFileW(hdrop, index, Some(buffer.as_mut_slice())) };
                buffer.truncate(written as usize);
                paths.push(PathBuf::from(String::from_utf16_lossy(&buffer)));
            }
            unsafe {
                DragFinish(hdrop);
            }
            if !paths.is_empty() {
                let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
                let scale = dpi as f32 / 96.0;
                let margin = with_window_value(hwnd, |window| window.margin(hwnd)).unwrap_or(0);
                let (x, y) = if has_point {
                    (
                        (point.x - margin) as f32 / scale,
                        (point.y - margin) as f32 / scale,
                    )
                } else {
                    (0.0, 0.0)
                };
                with_window(hwnd, |window| {
                    window.push(hwnd, AppEvent::FilesDropped { x, y, paths });
                });
            }
            LRESULT(0)
        }
        WM_SIZE => {
            let (width, height) = (loword(lparam.0), hiword(lparam.0));
            let minimized = wparam.0 == SIZE_MINIMIZED as usize;
            with_window(hwnd, |window| {
                let scale = window.dpi as f32 / 96.0;
                let margin = window.margin(hwnd);
                // 用户拖拽后的高度作为下次出现动画的目标；动画自身的缩放不覆盖它。
                if !minimized && window.height_animation.is_none() {
                    window.resting_height = (height - margin * 2).max(1) as f32;
                }
                window.push(
                    hwnd,
                    AppEvent::Resized {
                        width: (width - margin * 2).max(1) as f32 / scale,
                        height: (height - margin * 2).max(1) as f32 / scale,
                    },
                );
                window.sync_mask(hwnd);
                if minimized {
                    window.hide_owned();
                }
            });
            LRESULT(0)
        }
        WM_SHOWWINDOW => {
            let visible = wparam.0 != 0;
            with_window(hwnd, |window| {
                if visible {
                    if let Some(mask) = &window.mask_window {
                        let active = window.mask.is_some_and(|mask| mask.color.a > 0)
                            && !unsafe { IsIconic(hwnd) }.as_bool();
                        mask.show(active);
                        if active {
                            mask.raise(window.top_most);
                        }
                    }
                } else {
                    window.hide_owned();
                }
            });
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let dpi = ((wparam.0 >> 16) & 0xFFFF) as u32;
            with_window(hwnd, |window| window.set_dpi(hwnd, dpi));
            let suggested = unsafe { &*(lparam.0 as *const RECT) };
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    suggested.left,
                    suggested.top,
                    suggested.right - suggested.left,
                    suggested.bottom - suggested.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            LRESULT(0)
        }
        WM_GETMINMAXINFO => {
            with_window(hwnd, |window| {
                let (width, height) = window.min_track_size();
                let info = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
                info.ptMinTrackSize.x = width;
                info.ptMinTrackSize.y = height;
                if window.caption_height.is_some() {
                    // WS_POPUP 默认最大化到整屏；按当前显示器工作区排，别盖任务栏。
                    let work = monitor::work_area_of_window(hwnd);
                    let info = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
                    info.ptMaxPosition.x = work.left;
                    info.ptMaxPosition.y = work.top;
                    info.ptMaxSize.x = work.right - work.left;
                    info.ptMaxSize.y = work.bottom - work.top;
                }
            });
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let hit = (lparam.0 & 0xFFFF) as u32;
            // 手动拖拽缩放时即使命中码变成 HTCLIENT，也保持按下时确定的缩放光标。
            let resizing = with_window_value(hwnd, |window| {
                window.resize_drag.as_ref().map(|drag| drag.cursor)
            })
            .flatten();
            if let Some(kind) = resizing.or_else(|| resize_cursor_kind(hit)) {
                set_system_cursor(kind);
                return LRESULT(1);
            }
            // 客户区用应用设置的指针；标题栏 / 非缩放边框仍交给系统。
            if hit == HTCLIENT {
                with_window(hwnd, |window| window.apply_cursor());
                return LRESULT(1);
            }
            unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
        }
        WM_MOUSEMOVE => {
            // 进了客户区才登记离开消息；重复登记会重置跟踪，开销很小。
            let mut track = TRACKMOUSEEVENT {
                cbSize: core::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            unsafe {
                let _ = TrackMouseEvent(&mut track);
            }
            if let Some(drag) = with_window_value(hwnd, |window| window.resize_drag).flatten() {
                let min =
                    with_window_value(hwnd, |window| window.min_track_size()).unwrap_or((1, 1));
                resize_window(hwnd, &drag, min);
                return LRESULT(0);
            }
            let (x, y) = mouse_point(hwnd, lparam.0);
            with_window(hwnd, |window| {
                // 系统在光标没动时也会重复发 WM_MOUSEMOVE；每次都重画会和贴图互相触发，
                // 形成持续重绘。位置没变就丢掉。
                if window.last_pointer == Some((x, y)) {
                    return;
                }
                window.last_pointer = Some((x, y));
                if let Some(drag) = &window.scroll_drag {
                    let offset = drag.target.offset_for(x, y, drag.grab);
                    drag.target.set_offset(offset);
                    window.redraw(hwnd);
                    return;
                }
                if let Some(drag) = &window.slide_drag {
                    let name = drag.name.clone();
                    let value = slide_rail_value(
                        x - drag.grab,
                        drag.left,
                        drag.right,
                        drag.minimum,
                        drag.maximum,
                    );
                    let fraction = if drag.right > drag.left {
                        ((x - drag.grab - drag.left) / (drag.right - drag.left)).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    crate::view::set_numeric_slide_rail_drag(
                        hwnd.0 as isize,
                        &name,
                        Some(fraction),
                    );
                    window.push(hwnd, AppEvent::SlideRailChanged { name, value });
                    window.redraw(hwnd);
                    return;
                }
                window.push(hwnd, AppEvent::MouseMoved { x, y });
            });
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            with_window(hwnd, |window| {
                if window.last_pointer.is_none() {
                    return;
                }
                window.last_pointer = None;
                window.push(hwnd, AppEvent::MouseLeft);
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN | WM_RBUTTONUP
        | WM_MBUTTONDOWN | WM_MBUTTONUP | WM_MBUTTONDBLCLK => {
            if with_window_value(hwnd, |window| window.resize_drag.is_some()).unwrap_or(false) {
                if message == WM_LBUTTONUP {
                    with_window(hwnd, |window| window.resize_drag = None);
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                }
                return LRESULT(0);
            }
            let (x, y) = mouse_point(hwnd, lparam.0);
            let button = match message {
                WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK => MouseButton::Left,
                WM_MBUTTONDOWN | WM_MBUTTONUP | WM_MBUTTONDBLCLK => MouseButton::Middle,
                _ => MouseButton::Right,
            };
            let pressed = matches!(
                message,
                WM_LBUTTONDOWN
                    | WM_LBUTTONDBLCLK
                    | WM_RBUTTONDOWN
                    | WM_MBUTTONDOWN
                    | WM_MBUTTONDBLCLK
            );
            let mut release_capture = false;
            with_window(hwnd, |window| {
                // 左键按在滚动条上：窗口壳自己拖，应用既收不到按下也收不到点击。
                if message == WM_LBUTTONDOWN
                    && let Some(target) = window.scroll_target_at(x, y)
                {
                    let grab = target.grab(x, y);
                    target.set_offset(target.offset_for(x, y, grab));
                    window.scroll_animation = None;
                    window.pressed_region = None;
                    window.scroll_drag = Some(ScrollDrag { target, grab });
                    let _ = unsafe { SetCapture(hwnd) };
                    window.redraw(hwnd);
                    return;
                }
                if message == WM_LBUTTONUP
                    && let Some(drag) = window.scroll_drag.take()
                {
                    // 松开时再按一次，保证停在最终指针位置而不是上一条移动消息。
                    drag.target
                        .set_offset(drag.target.offset_for(x, y, drag.grab));
                    release_capture = true;
                    window.redraw(hwnd);
                    return;
                }
                if message == WM_LBUTTONUP
                    && let Some(drag) = window.slide_drag.take()
                {
                    // 松开时补最后一帧，保证停在最终指针位置。
                    let value = slide_rail_value(
                        x - drag.grab,
                        drag.left,
                        drag.right,
                        drag.minimum,
                        drag.maximum,
                    );
                    crate::view::set_numeric_slide_rail_drag(hwnd.0 as isize, &drag.name, None);
                    window.push(
                        hwnd,
                        AppEvent::SlideRailChanged {
                            name: drag.name,
                            value,
                        },
                    );
                    release_capture = true;
                    window.redraw(hwnd);
                    return;
                }

                let hit_region = window
                    .regions
                    .iter()
                    .rev()
                    .find(|region| region.contains(x, y));
                let disabled = hit_region.is_some_and(|region| {
                    region.handlers.iter().any(|(event, _)| event == "disabled")
                });
                let hit = hit_region.map(|region| region.name.clone());
                if disabled {
                    // 禁用的控件吞掉这次点击，不派 RegionClicked / Changed，
                    // 也不把点击透传给下层区域。
                    window.pressed_region = None;
                } else if message == WM_LBUTTONDOWN {
                    // 数值滑轨只有滑块有区域：按在滑块上就进入拖动，不派 RegionClicked。
                    let slide = hit.as_ref().and_then(|name| {
                        window
                            .regions
                            .iter()
                            .rev()
                            .find(|region| region.name == *name)
                            .and_then(|region| {
                                let text = region
                                    .handlers
                                    .iter()
                                    .find(|(event, _)| event == "slide_rail_track")
                                    .map(|(_, value)| value.clone())?;
                                let mut parts = text.split(',');
                                let left = parts.next()?.parse::<f32>().ok()?;
                                let right = parts.next()?.parse::<f32>().ok()?;
                                let center = parts.next()?.parse::<f32>().ok()?;
                                let minimum = parts.next()?.parse::<i64>().ok()?;
                                let maximum = parts.next()?.parse::<i64>().ok()?;
                                Some((name.clone(), left, right, x - center, minimum, maximum))
                            })
                    });
                    if let Some((name, left, right, grab, minimum, maximum)) = slide {
                        crate::view::set_numeric_slide_rail_drag(hwnd.0 as isize, &name, None);
                        window.slide_drag = Some(SlideDrag {
                            name,
                            left,
                            right,
                            grab,
                            minimum,
                            maximum,
                        });
                        window.pressed_region = None;
                        let _ = unsafe { SetCapture(hwnd) };
                        window.redraw(hwnd);
                    } else {
                        // 单选按钮 / 复选框 / 开关 / 下拉按钮都按「按下即切换」：在 down 就派各自的
                        // Changed 事件，不再等 up；普通按钮仍按「按下 + 松开」才触发。
                        let drop_down = hit.as_ref().and_then(|name| {
                            window
                                .regions
                                .iter()
                                .rev()
                                .find(|region| region.name == *name)
                                .and_then(|region| {
                                    let expanded = region
                                        .handlers
                                        .iter()
                                        .find(|(event, _)| event == "drop_down_toggle")
                                        .map(|(_, value)| value == "true")?;
                                    Some((name.clone(), expanded))
                                })
                        });
                        let radio = hit.as_ref().and_then(|name| {
                            window
                                .regions
                                .iter()
                                .rev()
                                .find(|region| region.name == *name)
                                .and_then(|region| {
                                    let group = region
                                        .handlers
                                        .iter()
                                        .find(|(event, _)| event == "radio_changed")
                                        .map(|(_, group)| group.clone())?;
                                    let value = region
                                        .handlers
                                        .iter()
                                        .find(|(event, _)| event == "radio_value")
                                        .map(|(_, value)| value == "true")?;
                                    Some((name.clone(), group, value))
                                })
                        });
                        let check_box = hit.as_ref().and_then(|name| {
                            window
                                .regions
                                .iter()
                                .rev()
                                .find(|region| region.name == *name)
                                .and_then(|region| {
                                    let value = region
                                        .handlers
                                        .iter()
                                        .find(|(event, _)| event == "check_box_value")
                                        .map(|(_, value)| value == "true")?;
                                    Some((name.clone(), value))
                                })
                        });
                        let switch = hit.as_ref().and_then(|name| {
                            window
                                .regions
                                .iter()
                                .rev()
                                .find(|region| region.name == *name)
                                .and_then(|region| {
                                    let value = region
                                        .handlers
                                        .iter()
                                        .find(|(event, _)| event == "switch_value")
                                        .map(|(_, value)| value == "true")?;
                                    Some((name.clone(), value))
                                })
                        });
                        let button_slide_rail = hit.as_ref().and_then(|name| {
                            window
                                .regions
                                .iter()
                                .rev()
                                .find(|region| region.name == *name)
                                .and_then(|region| {
                                    let value = region
                                        .handlers
                                        .iter()
                                        .find(|(event, _)| event == "button_slide_rail_index")
                                        .map(|(_, value)| value.clone())?;
                                    let (control, index) = value.split_once('\u{1f}')?;
                                    Some((control.to_owned(), index.parse::<usize>().ok()?))
                                })
                        });
                        if let Some((name, expanded)) = drop_down {
                            window.push(hwnd, AppEvent::RegionClicked(name.clone()));
                            window.push(
                                hwnd,
                                AppEvent::DropDownButtonChanged {
                                    name,
                                    expanded: !expanded,
                                },
                            );
                            window.pressed_region = None;
                        } else if let Some((name, group, value)) = radio {
                            window.push(hwnd, AppEvent::RegionClicked(name.clone()));
                            if !value {
                                window.push(
                                    hwnd,
                                    AppEvent::RadioButtonChanged {
                                        name,
                                        group,
                                        value: true,
                                    },
                                );
                            }
                            window.pressed_region = None;
                        } else if let Some((name, value)) = check_box {
                            window.push(hwnd, AppEvent::RegionClicked(name.clone()));
                            window.push(
                                hwnd,
                                AppEvent::CheckBoxChanged {
                                    name,
                                    value: !value,
                                },
                            );
                            window.pressed_region = None;
                        } else if let Some((name, value)) = switch {
                            window.push(hwnd, AppEvent::RegionClicked(name.clone()));
                            window.push(
                                hwnd,
                                AppEvent::SwitchChanged {
                                    name,
                                    value: !value,
                                },
                            );
                            window.pressed_region = None;
                        } else if let Some((name, index)) = button_slide_rail {
                            // AppLayout 靠区域名更新内部选中项；直接使用 View 的应用
                            // 也可以只监听结构化事件。
                            if let Some(region) = &hit {
                                window.push(hwnd, AppEvent::RegionClicked(region.clone()));
                            }
                            if let Ok(selected_index) = u16::try_from(index) {
                                window.push(
                                    hwnd,
                                    AppEvent::ButtonSlideRailSelectedIndexChanged {
                                        name,
                                        selected_index,
                                    },
                                );
                            }
                            window.pressed_region = None;
                        } else {
                            window.pressed_region = hit;
                        }
                    }
                } else if message == WM_LBUTTONDBLCLK {
                    if let Some(name) = hit.as_ref() {
                        window.push(hwnd, AppEvent::RegionDoubleClicked(name.clone()));
                    }
                    window.pressed_region = hit;
                } else if message == WM_LBUTTONUP
                    && let Some(name) = window.pressed_region.take()
                    && hit.as_deref() == Some(name.as_str())
                    && !window.title_bar_action(hwnd, &name)
                {
                    window.push(hwnd, AppEvent::RegionClicked(name));
                }
                window.push(
                    hwnd,
                    AppEvent::MouseButton {
                        button,
                        pressed,
                        x,
                        y,
                    },
                )
            });
            if release_capture {
                let _ = unsafe { ReleaseCapture() };
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            // 捕获被系统或别的窗口拿走时，拖拽不会再收到松开消息，直接结束。
            with_window(hwnd, |window| {
                let scroll = window.scroll_drag.take().is_some();
                let slide = window.slide_drag.take();
                if let Some(drag) = &slide {
                    crate::view::set_numeric_slide_rail_drag(hwnd.0 as isize, &drag.name, None);
                }
                let resize = window.resize_drag.take().is_some();
                if scroll || slide.is_some() || resize {
                    window.redraw(hwnd);
                }
            });
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16 as f32 / 120.0;
            let (x, y) = wheel_point(hwnd, lparam.0);
            let mut consumed = false;
            let axis = if key_down(VK_SHIFT) {
                ScrollAxis::Horizontal
            } else {
                ScrollAxis::Vertical
            };
            with_window(hwnd, |window| {
                if let Some(name) = window.button_slide_rail_at(x, y) {
                    // 按钮滑轨自己的滚轮语义：向上滚 = 上一项，向下滚 = 下一项。
                    if delta != 0.0 {
                        let step = if delta > 0.0 { -1 } else { 1 };
                        window.push(hwnd, AppEvent::ButtonSlideRailWheel { name, delta: step });
                    }
                    consumed = true;
                } else if let Some(target) = window.scroll_target_for_wheel(x, y, axis) {
                    if target.smooth() {
                        window.start_scroll_animation(target, delta);
                    } else {
                        window.scroll_animation = None;
                        target.set_offset(target.wheel_offset(delta));
                    }
                    window.redraw(hwnd);
                    consumed = true;
                }
            });
            if !consumed {
                with_window(hwnd, |window| {
                    window.push(hwnd, AppEvent::MouseWheel { delta })
                });
            }
            LRESULT(0)
        }
        WM_USER_EVENT => {
            with_window(hwnd, |window| {
                window.drain_user_events();
                window.redraw(hwnd);
            });
            LRESULT(0)
        }
        WM_SCROLL_BY => {
            // 辅助窗口没有自己的输入焦点，滚轮由 owner 转发到这里再走本窗口的平滑动画。
            let delta = f32::from_bits(lparam.0 as u32);
            with_window(hwnd, |window| {
                if let Some(target) = window
                    .scroll_targets
                    .iter()
                    .rev()
                    .find(|target| target.axis() == ScrollAxis::Vertical)
                    .cloned()
                {
                    if target.smooth() {
                        window.start_scroll_animation(target, delta);
                    } else {
                        window.scroll_animation = None;
                        target.set_offset(target.wheel_offset(delta));
                    }
                    window.redraw(hwnd);
                }
            });
            LRESULT(0)
        }
        WM_KEYDOWN | WM_KEYUP => {
            {
                let eaten = route_tsf_key(hwnd, message, wparam, lparam);
                if message == WM_KEYDOWN {
                    with_window(hwnd, |window| window.ime_key_eaten = eaten);
                }
                if eaten {
                    return LRESULT(0);
                }
            }
            let pressed = message == WM_KEYDOWN;
            let vk = wparam.0 as u32;
            with_window(hwnd, |window| {
                window.push(hwnd, AppEvent::Key { vk, pressed })
            });
            LRESULT(0)
        }
        WM_IME_STARTCOMPOSITION => {
            if tsf_active(hwnd) {
                return LRESULT(0);
            }
            with_window(hwnd, |window| window.apply_ime_caret(hwnd));
            LRESULT(0)
        }
        WM_IME_COMPOSITION => {
            if tsf_active(hwnd) {
                with_window(hwnd, |window| window.drain_tsf_events(hwnd));
                return LRESULT(0);
            }
            // 没有自绘编辑框光标（未聚焦 / 数字模式）时不接收组合串。
            if !ime_caret_ready(hwnd) {
                return LRESULT(0);
            }
            with_window(hwnd, |window| window.apply_ime_caret(hwnd));
            let himc = unsafe { ImmGetContext(hwnd) };
            if !himc.is_invalid() {
                let flags = lparam.0 as u32;
                let result = (flags & GCS_RESULTSTR.0 != 0)
                    .then(|| composition_string(himc, GCS_RESULTSTR))
                    .flatten()
                    .filter(|text| !text.is_empty());
                if let Some(text) = result {
                    crate::text_tsf::debug_log(|| format!("IMM32 提交 {text:?}"));
                    with_window(hwnd, |window| {
                        window.push(hwnd, AppEvent::ImeCommit(text));
                        // IME 通常还会补一个 WM_IME_CHAR / WM_CHAR；短暂屏蔽避免重复。
                        window.ime_commit_until = Some(Instant::now() + Duration::from_millis(100));
                    });
                } else if flags & GCS_COMPSTR.0 != 0 {
                    let text = composition_string(himc, GCS_COMPSTR).unwrap_or_default();
                    crate::text_tsf::debug_log(|| format!("IMM32 组合 {text:?}"));
                    with_window(hwnd, |window| window.push(hwnd, AppEvent::ImePreedit(text)));
                }
                unsafe {
                    let _ = ImmReleaseContext(hwnd, himc);
                }
                // IME 可能在处理组合串时自己移动过候选窗，读完再定位一次。
                with_window(hwnd, |window| window.apply_ime_caret(hwnd));
            }
            LRESULT(0)
        }
        WM_IME_ENDCOMPOSITION => {
            if tsf_active(hwnd) {
                with_window(hwnd, |window| window.drain_tsf_events(hwnd));
                return LRESULT(0);
            }
            if !ime_caret_ready(hwnd) {
                return LRESULT(0);
            }
            with_window(hwnd, |window| window.push(hwnd, AppEvent::ImeCancel));
            LRESULT(0)
        }
        WM_IME_NOTIFY => {
            if tsf_active(hwnd) {
                with_window(hwnd, |window| window.drain_tsf_events(hwnd));
                return LRESULT(0);
            }
            with_window(hwnd, |window| window.apply_ime_caret(hwnd));
            LRESULT(0)
        }
        WM_CHAR | WM_IME_CHAR => {
            let mut suppressed = false;
            with_window(hwnd, |window| {
                if std::mem::take(&mut window.ime_key_eaten) {
                    suppressed = true;
                }
                suppressed |= window
                    .ime_commit_until
                    .is_some_and(|until| Instant::now() < until);
            });
            if suppressed {
                crate::text_tsf::debug_log(|| format!("WM_CHAR {} 被屏蔽", wparam.0));
                return LRESULT(0);
            }
            if let Some(text) = char::from_u32(wparam.0 as u32)
                && !text.is_control()
            {
                crate::text_tsf::debug_log(|| format!("WM_CHAR {text:?} → 插入正文"));
                with_window(hwnd, |window| {
                    window.push(hwnd, AppEvent::Text(text.to_string()))
                });
            }
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => {
            let no_activate = with_window_value(hwnd, |window| window.no_activate).unwrap_or(false);
            if no_activate {
                LRESULT(MA_NOACTIVATE as isize)
            } else {
                unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
            }
        }
        WM_INPUTLANGCHANGE => {
            with_window(hwnd, |window| window.sync_ime_backend(hwnd));
            unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
        }
        WM_SETFOCUS | WM_KILLFOCUS => {
            let focused = message == WM_SETFOCUS;
            crate::text_tsf::debug_log(|| format!("窗口焦点：{focused} hwnd={}", hwnd.0 as isize));
            with_window(hwnd, |window| {
                if focused {
                    // 切走再切回来时输入法可能已经变了，重新选后端。
                    window.sync_ime_backend(hwnd);
                }
                if let Some(tsf) = &window.tsf {
                    // 只有非数字的自绘编辑框持有焦点时才把 TSF 文档设为焦点；
                    // 否则输入法仍会拿到按键（数字框也会被组字）。
                    if focused && window.self_drawn_focus {
                        tsf.context.focus();
                    } else {
                        tsf.context.blur();
                    }
                }
                if !focused {
                    crate::text_tsf::clear_focus();
                }
            });
            with_window(hwnd, |window| window.push(hwnd, AppEvent::Focused(focused)));
            LRESULT(0)
        }
        WM_MOVE => {
            // 编辑框宿主按客户区坐标摆位，窗口移动后要重画一帧把它们挪过去。
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            with_window(hwnd, |window| {
                window.push(hwnd, AppEvent::Moved);
                window.sync_mask(hwnd);
            });
            LRESULT(0)
        }
        WM_EXITSIZEMOVE => {
            // 一次拖动 / 缩放结束再落盘，避免 WM_MOVE 期间连续写文件。
            with_window(hwnd, |window| window.remember_position(hwnd));
            LRESULT(0)
        }
        WM_SYSCOMMAND => {
            let command = (wparam.0 & 0xFFF0) as u32;
            let (movable, allow_resize) =
                with_window_value(hwnd, |window| (window.movable, window.allow_resize))
                    .unwrap_or((true, false));
            if (command == SC_MOVE && !movable) || (command == SC_SIZE && !allow_resize) {
                LRESULT(0)
            } else {
                unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
            }
        }
        // 无边框窗口自己也占满整个窗口，非客户区清零后 `GetClientRect` 就是整窗。
        WM_NCCALCSIZE => LRESULT(0),
        WM_NCHITTEST => {
            let mut point = POINT {
                x: loword(lparam.0),
                y: hiword(lparam.0),
            };
            unsafe {
                let _ = ScreenToClient(hwnd, &mut point);
            }
            let scale = unsafe { GetDpiForWindow(hwnd) } as f32 / 96.0;
            let (margin, caption, movable, allow_resize) = with_window_value(hwnd, |window| {
                (
                    window.margin(hwnd),
                    window.caption_height,
                    window.movable,
                    window.allow_resize,
                )
            })
            .unwrap_or((0, None, true, false));
            let mut client = RECT::default();
            unsafe {
                let _ = GetClientRect(hwnd, &mut client);
            }
            if point.x < margin
                || point.y < margin
                || point.x >= client.right - margin
                || point.y >= client.bottom - margin
            {
                return LRESULT(HTTRANSPARENT as isize);
            }
            let content = (
                (point.x - margin) as f32 / scale,
                (point.y - margin) as f32 / scale,
            );
            if allow_resize && !is_zoomed(hwnd) {
                let width = (client.right - margin * 2) as f32 / scale;
                let height = (client.bottom - margin * 2) as f32 / scale;
                let border = (RESIZE_BORDER * scale).max(3.0);
                if let Some(hit) = resize_hit_test(content.0, content.1, width, height, border) {
                    return LRESULT(hit as isize);
                }
            }
            if let Some(caption_height) = caption
                && content.1 < caption_height
            {
                let over_region = with_window_value(hwnd, |window| {
                    window
                        .regions
                        .iter()
                        .rev()
                        .any(|region| region.contains(content.0, content.1))
                })
                .unwrap_or(false);
                if over_region || !movable {
                    LRESULT(HTCLIENT as isize)
                } else {
                    LRESULT(HTCAPTION as isize)
                }
            } else {
                LRESULT(HTCLIENT as isize)
            }
        }
        WM_NCLBUTTONDOWN => {
            let hit = wparam.0 as u32;
            let cursor = resize_cursor_kind(hit);
            let edges = resize_edges(hit);
            if let (Some(cursor), Some(edges)) = (cursor, edges)
                && with_window_value(hwnd, |window| window.allow_resize && !is_zoomed(hwnd))
                    .unwrap_or(false)
            {
                let mut start_rect = RECT::default();
                let mut start_pointer = POINT::default();
                unsafe {
                    let _ = GetWindowRect(hwnd, &mut start_rect);
                    let _ = GetCursorPos(&mut start_pointer);
                    let _ = SetCapture(hwnd);
                }
                with_window(hwnd, |window| {
                    window.resize_drag = Some(WindowResizeDrag {
                        edges,
                        start_rect,
                        start_pointer,
                        cursor,
                    });
                });
                set_system_cursor(cursor);
                LRESULT(0)
            } else {
                unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
            }
        }
        WM_NCLBUTTONDBLCLK => {
            let caption = with_window_value(hwnd, |window| {
                window.caption_height.is_some() && window.movable && window.show_maximize
            })
            .unwrap_or(false);
            if caption && wparam.0 as i32 == HTCAPTION as i32 {
                apply_window_command(hwnd, WindowCommand::ToggleMaximize);
                LRESULT(0)
            } else {
                unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
            }
        }
        WM_TRAY_ICON => {
            if let Some(event) = tray::click_event(lparam.0) {
                with_window(hwnd, |window| {
                    window.push(hwnd, AppEvent::Tray(event.clone()))
                });
                if event == TrayEvent::RightClick {
                    let tray = with_window_value(hwnd, |window| window.tray.clone()).flatten();
                    if let Some(tray) = tray
                        && let Some(menu) = tray.show_menu()
                    {
                        with_window(hwnd, |window| window.push(hwnd, AppEvent::Tray(menu)));
                    }
                }
                // 隐藏 / 最小化时没有 WM_PAINT，托盘菜单的显示 / 退出必须当场处理。
                let needs_pump = !unsafe { IsWindowVisible(hwnd).as_bool() }
                    || unsafe { IsIconic(hwnd).as_bool() };
                if needs_pump {
                    pump_window(hwnd);
                }
            }
            LRESULT(0)
        }
        message if message == taskbar_created_message() => {
            let tray = with_window_value(hwnd, |window| window.tray.clone()).flatten();
            if let Some(tray) = tray {
                tray.readd();
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            request_close(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            with_window(hwnd, |window| window.remember_position(hwnd));
            // 托盘 / 蒙版析构可能重入窗口过程；先摘出来，离开借用后再 drop。
            let state = WINDOWS
                .with(|windows| windows.borrow().get(&(hwnd.0 as isize)).cloned())
                .map(|window| {
                    let mut window = window.borrow_mut();
                    (window.tray.take(), window.mask_window.take())
                });
            if let Some((tray, mask)) = state {
                drop(tray);
                drop(mask);
            }
            LRESULT(0)
        }
        WM_NCDESTROY => {
            SHADOW_MARGINS.with(|margins| {
                margins.borrow_mut().remove(&(hwnd.0 as isize));
            });
            let empty = WINDOWS.with(|windows| {
                let mut windows = windows.borrow_mut();
                windows.remove(&(hwnd.0 as isize));
                windows.is_empty()
            });
            if empty && QUIT_WHEN_EMPTY.with(Cell::get) {
                unsafe { PostQuitMessage(0) };
            }
            unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

/// 区域命中形状的外接矩形（内容点）。
fn shape_bounds(shape: &HitShape) -> Option<(f32, f32, f32, f32)> {
    match shape {
        HitShape::Rect(rect) => Some((rect.x, rect.y, rect.width, rect.height)),
        HitShape::RoundRect {
            x,
            y,
            width,
            height,
            ..
        } => Some((*x, *y, *width, *height)),
        HitShape::Circle { cx, cy, radius } => {
            Some((cx - radius, cy - radius, radius * 2.0, radius * 2.0))
        }
        HitShape::Segment {
            from,
            to,
            thickness,
        } => {
            let half = thickness * 0.5;
            Some((
                from.0.min(to.0) - half,
                from.1.min(to.1) - half,
                (from.0 - to.0).abs() + thickness,
                (from.1 - to.1).abs() + thickness,
            ))
        }
        HitShape::Path { contours } => {
            let mut min_x = f32::MAX;
            let mut min_y = f32::MAX;
            let mut max_x = f32::MIN;
            let mut max_y = f32::MIN;
            for (x, y) in contours.iter().flatten() {
                min_x = min_x.min(*x);
                min_y = min_y.min(*y);
                max_x = max_x.max(*x);
                max_y = max_y.max(*y);
            }
            (min_x <= max_x).then_some((min_x, min_y, max_x - min_x, max_y - min_y))
        }
    }
}

/// 自绘编辑框的 TSF 会话是否在跑；在跑时不再走主窗口的 IMM32 兼容层。
fn tsf_active(hwnd: HWND) -> bool {
    with_window_value(hwnd, |window| window.tsf.is_some()).unwrap_or(false)
}

/// 当前是否有自绘编辑框光标（数字模式 / 未聚焦时不接受 IMM32 组合串）。
fn ime_caret_ready(hwnd: HWND) -> bool {
    with_window_value(hwnd, |window| window.ime_caret.is_some()).unwrap_or(false)
}

fn route_tsf_key(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> bool {
    // 只有自绘编辑框拿到焦点时才把按键交给 TSF，否则普通快捷键会被输入法截走。
    let (focused, has_tsf, eaten) = with_window_value(hwnd, |window| {
        let focused = window.ime_caret.is_some();
        let has_tsf = window.tsf.is_some();
        let eaten = focused
            && window
                .tsf
                .as_ref()
                .is_some_and(|tsf| tsf.context.key(message, wparam, lparam));
        (focused, has_tsf, eaten)
    })
    .unwrap_or((false, false, false));
    crate::text_tsf::debug_log(|| {
        format!(
            "route_tsf_key msg={message} vk={} focused={focused} tsf={has_tsf} eaten={eaten}",
            wparam.0
        )
    });
    if !eaten && message == WM_KEYDOWN {
        crate::text_tsf::debug_log(|| {
            format!(
                "未吃键，当前输入法 {}",
                crate::text_tsf::tsf::active_profile()
            )
        });
    }
    if eaten {
        with_window(hwnd, |window| window.drain_tsf_events(hwnd));
    }
    eaten
}

/// 把新窗口登记到线程本地表；位置 API 同时记一份阴影边距。
fn register_window(hwnd: HWND, window: Rc<RefCell<AppWindow>>) {
    let id = hwnd.0 as isize;
    let margin = window.borrow().shadow_margin;
    WINDOWS.with(|windows| windows.borrow_mut().insert(id, window));
    SHADOW_MARGINS.with(|margins| margins.borrow_mut().insert(id, margin));
}

fn with_window(hwnd: HWND, action: impl FnOnce(&mut AppWindow)) {
    WINDOWS.with(|windows| {
        let window = windows.borrow().get(&(hwnd.0 as isize)).cloned();
        let Some(window) = window else {
            return;
        };
        match window.try_borrow_mut() {
            Ok(mut window) => action(&mut window),
            // 同步消息（拖窗口、焦点变化、宿主析构）可能在上一条消息的借用里重入；跳过这一条，
            // 下一次 WM_PAINT / 输入消息会补上状态。
            Err(_) => tracing::warn!(hwnd = hwnd.0 as isize, "窗口过程重入，跳过一条消息"),
        }
    });
}

fn with_window_value<T>(hwnd: HWND, action: impl FnOnce(&AppWindow) -> T) -> Option<T> {
    WINDOWS.with(|windows| {
        let window = windows.borrow().get(&(hwnd.0 as isize)).cloned();
        window.and_then(|window| window.try_borrow().ok().map(|window| action(&window)))
    })
}

/// 本线程 CloudUI 窗口的自绘阴影边距；外部窗口返回 `None`。
pub(crate) fn cloud_window_margin(hwnd: HWND) -> Option<i32> {
    SHADOW_MARGINS.with(|margins| margins.borrow().get(&(hwnd.0 as isize)).copied())
}

/// 窗口边缘缩放命中；`None` = 不在缩放边框上。
///
/// 四角优先于四边，边框宽度是逻辑点，调用方先按 DPI 换算。
fn resize_hit_test(x: f32, y: f32, width: f32, height: f32, border: f32) -> Option<u32> {
    let left = x <= border;
    let right = x >= width - border;
    let top = y <= border;
    let bottom = y >= height - border;
    match (left, right, top, bottom) {
        (true, _, true, _) => Some(HTTOPLEFT),
        (_, true, true, _) => Some(HTTOPRIGHT),
        (true, _, _, true) => Some(HTBOTTOMLEFT),
        (_, true, _, true) => Some(HTBOTTOMRIGHT),
        (true, _, _, _) => Some(HTLEFT),
        (_, true, _, _) => Some(HTRIGHT),
        (_, _, true, _) => Some(HTTOP),
        (_, _, _, true) => Some(HTBOTTOM),
        _ => None,
    }
}

/// 缩放命中码对应的鼠标指针；`None` = 不是缩放边缘。
fn resize_cursor_kind(hit: u32) -> Option<CursorKind> {
    match hit {
        HTLEFT | HTRIGHT => Some(CursorKind::SizeEw),
        HTTOP | HTBOTTOM => Some(CursorKind::SizeNs),
        HTTOPLEFT | HTBOTTOMRIGHT => Some(CursorKind::SizeNwse),
        HTTOPRIGHT | HTBOTTOMLEFT => Some(CursorKind::SizeNesw),
        _ => None,
    }
}

/// 缩放命中码对应的窗口边缘。
fn resize_edges(hit: u32) -> Option<WindowResizeEdges> {
    let mut edges = WindowResizeEdges::default();
    match hit {
        HTLEFT | HTTOPLEFT | HTBOTTOMLEFT => edges.left = true,
        _ => {}
    }
    match hit {
        HTRIGHT | HTTOPRIGHT | HTBOTTOMRIGHT => edges.right = true,
        _ => {}
    }
    match hit {
        HTTOP | HTTOPLEFT | HTTOPRIGHT => edges.top = true,
        _ => {}
    }
    match hit {
        HTBOTTOM | HTBOTTOMLEFT | HTBOTTOMRIGHT => edges.bottom = true,
        _ => {}
    }
    (edges.left || edges.right || edges.top || edges.bottom).then_some(edges)
}

/// 按当前指针位置手动调整窗口矩形，并保持缩放光标。
///
/// 调用时不能持有 `AppWindow` 的可变借用：`SetWindowPos` 会同步派发 `WM_SIZE`，
/// 窗口过程要在那里更新布局。
fn resize_window(hwnd: HWND, drag: &WindowResizeDrag, min: (i32, i32)) {
    let (min_width, min_height) = min;
    let mut pointer = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pointer);
    }
    let dx = pointer.x - drag.start_pointer.x;
    let dy = pointer.y - drag.start_pointer.y;
    let mut rect = drag.start_rect;
    if drag.edges.left {
        rect.left = (drag.start_rect.left + dx).min(drag.start_rect.right - min_width);
    }
    if drag.edges.right {
        rect.right = (drag.start_rect.right + dx).max(drag.start_rect.left + min_width);
    }
    if drag.edges.top {
        rect.top = (drag.start_rect.top + dy).min(drag.start_rect.bottom - min_height);
    }
    if drag.edges.bottom {
        rect.bottom = (drag.start_rect.bottom + dy).max(drag.start_rect.top + min_height);
    }
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            None,
            rect.left,
            rect.top,
            (rect.right - rect.left).max(1),
            (rect.bottom - rect.top).max(1),
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
    set_system_cursor(drag.cursor);
}

fn set_system_cursor(kind: CursorKind) {
    let id = match kind {
        CursorKind::Arrow => IDC_ARROW,
        CursorKind::SizeNs => IDC_SIZENS,
        CursorKind::SizeEw => IDC_SIZEWE,
        CursorKind::SizeNwse => IDC_SIZENWSE,
        CursorKind::SizeNesw => IDC_SIZENESW,
        CursorKind::IBeam => IDC_IBEAM,
    };
    if let Ok(cursor) = unsafe { LoadCursorW(None, id) } {
        unsafe {
            let _ = SetCursor(Some(cursor));
        }
    }
}

fn loword(value: isize) -> i32 {
    (value as u32 & 0xFFFF) as u16 as i16 as i32
}

fn hiword(value: isize) -> i32 {
    ((value as u32 >> 16) & 0xFFFF) as u16 as i16 as i32
}

fn mouse_point(hwnd: HWND, lparam: isize) -> (f32, f32) {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    let scale = dpi as f32 / 96.0;
    let margin = with_window_value(hwnd, |window| window.margin(hwnd)).unwrap_or(0);
    (
        (loword(lparam) - margin) as f32 / scale,
        (hiword(lparam) - margin) as f32 / scale,
    )
}

/// 滚轮的 `lparam` 是**屏幕坐标**：先转客户区，再按 DPI / 阴影边换算成内容坐标。
/// 三次 ease-out：t=0 时速度最大，t=1 时速度为 0。
fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

fn wheel_point(hwnd: HWND, lparam: isize) -> (f32, f32) {
    let mut point = POINT {
        x: loword(lparam),
        y: hiword(lparam),
    };
    unsafe {
        let _ = ScreenToClient(hwnd, &mut point);
    }
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    let scale = dpi as f32 / 96.0;
    let margin = with_window_value(hwnd, |window| window.margin(hwnd)).unwrap_or(0);
    (
        (point.x - margin) as f32 / scale,
        (point.y - margin) as f32 / scale,
    )
}

fn key_down(key: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(key.0 as i32) < 0 }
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
    buffer.truncate(copied as usize / 2);
    Some(String::from_utf16_lossy(&buffer))
}

fn is_zoomed(hwnd: HWND) -> bool {
    unsafe { IsZoomed(hwnd).as_bool() }
}

/// Explorer 重启后会广播 `TaskbarCreated`，收到时重新注册托盘图标。
fn taskbar_created_message() -> u32 {
    static MESSAGE: OnceLock<u32> = OnceLock::new();
    *MESSAGE.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) })
}

fn window_command_for_action(name: &str) -> Option<WindowCommand> {
    match name {
        MINIMIZE_ACTION => Some(WindowCommand::Minimize),
        MAXIMIZE_ACTION => Some(WindowCommand::ToggleMaximize),
        CLOSE_ACTION => Some(WindowCommand::Close),
        _ => None,
    }
}

/// 关闭窗口：启用高度动画时先播收起动画，播完再销毁；否则直接销毁。
fn request_close(hwnd: HWND) {
    let fading = std::cell::Cell::new(false);
    with_window(hwnd, |window| fading.set(window.begin_close_fade(hwnd)));
    if fading.get() {
        unsafe {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
        return;
    }
    let animate = std::cell::Cell::new(false);
    with_window(hwnd, |window| {
        animate.set(window.begin_close_animation(hwnd))
    });
    if animate.get() {
        unsafe {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
        return;
    }
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

/// 窗口高度动画期间要吞掉的输入消息。
fn blocks_input(hwnd: HWND, message: u32) -> bool {
    let animating = with_window_value(hwnd, |window| {
        window.use_window_animation && window.height_animation.is_some()
    })
    .unwrap_or(false);
    animating
        && matches!(
            message,
            WM_MOUSEMOVE
                | WM_MOUSELEAVE
                | WM_LBUTTONDOWN
                | WM_LBUTTONUP
                | WM_LBUTTONDBLCLK
                | WM_RBUTTONDOWN
                | WM_RBUTTONUP
                | WM_MOUSEWHEEL
                | WM_SETCURSOR
                | WM_KEYDOWN
                | WM_KEYUP
                | WM_CHAR
                | WM_IME_CHAR
                | WM_IME_STARTCOMPOSITION
                | WM_IME_COMPOSITION
                | WM_IME_ENDCOMPOSITION
                | WM_IME_NOTIFY
                | WM_NCLBUTTONDOWN
                | WM_NCLBUTTONDBLCLK
        )
}

fn apply_window_command(hwnd: HWND, command: WindowCommand) {
    match command {
        WindowCommand::Minimize => unsafe {
            let _ = ShowWindow(hwnd, SW_MINIMIZE);
        },
        WindowCommand::ToggleMaximize => {
            let command = if is_zoomed(hwnd) {
                SW_RESTORE
            } else {
                SW_MAXIMIZE
            };
            unsafe {
                let _ = ShowWindow(hwnd, command);
            }
        }
        WindowCommand::Show => {
            with_window(hwnd, |window| window.begin_show_animation(hwnd));
            unsafe {
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                } else {
                    let _ = ShowWindow(hwnd, SW_SHOW);
                }
                let _ = SetForegroundWindow(hwnd);
            }
        }
        WindowCommand::Hide => unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        },
        WindowCommand::Close => request_close(hwnd),
        WindowCommand::SetNoActivate(no_activate) => {
            with_window(hwnd, |window| window.no_activate = no_activate);
            unsafe {
                let mut style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
                if no_activate {
                    style |= WS_EX_NOACTIVATE.0;
                } else {
                    style &= !WS_EX_NOACTIVATE.0;
                }
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style as isize);
            }
        }
    }
}

/// 把这一帧里 `open_window` 登记的新窗口真正显示出来。
fn flush_pending_show() {
    let pending = PENDING_SHOW.with(|queue| std::mem::take(&mut *queue.borrow_mut()));
    for id in pending {
        let open = WINDOWS.with(|windows| windows.borrow().contains_key(&id));
        if !open {
            continue;
        }
        let hwnd = HWND(id as *mut _);
        let no_activate = with_window_value(hwnd, |window| window.no_activate).unwrap_or(false);
        unsafe {
            if no_activate {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                let _ = InvalidateRect(Some(hwnd), None, false);
            } else {
                let _ = ShowWindow(hwnd, SW_SHOW);
                let _ = SetForegroundWindow(hwnd);
            }
            let _ = UpdateWindow(hwnd);
        }
    }
}

/// 隐藏 / 最小化窗口收到托盘事件时，直接在消息里跑一遍 `Application::update`。
fn pump_window(hwnd: HWND) {
    let mut command = None;
    with_window(hwnd, |window| {
        window.pump(hwnd);
        command = window.pending_command.take();
    });
    if let Some(command) = command {
        apply_window_command(hwnd, command);
    }
    flush_pending_show();
}

impl crate::view::TextShaper for &Context {
    fn measure(
        &mut self,
        text: &str,
        slot: FontSlot,
        size: f32,
        family: Option<&str>,
        ligatures: bool,
    ) -> (f32, f32) {
        (*self).measure_text_family(text, slot, size, family, ligatures)
    }

    #[allow(clippy::too_many_arguments)]
    fn shape(
        &mut self,
        text: &str,
        slot: FontSlot,
        size: f32,
        family: Option<&str>,
        ligatures: bool,
        style: &cloud_ui_text::LayoutStyle,
    ) -> cloud_ui_text::ShapedText {
        (*self).shape_text(text, slot, size, family, ligatures, style)
    }

    fn supports_shaping(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cloud_ui_render::ScrollHandle;

    fn target(
        name: &str,
        axis: ScrollAxis,
        area: (f32, f32, f32, f32),
        track: (f32, f32, f32, f32),
    ) -> ScrollTarget {
        ScrollTarget {
            name: name.to_owned(),
            axis,
            area,
            track,
            thumb: track,
            max: 100.0,
            step: 20.0,
            smooth: false,
            handle: ScrollHandle::new(0.0),
        }
    }

    #[test]
    fn initial_window_origin_uses_explicit_position_or_centers() {
        let work = RECT {
            left: 100,
            top: 50,
            right: 1100,
            bottom: 850,
        };
        // 显式坐标是可见界面坐标，外框要往左上各扣 16px 阴影。
        assert_eq!(
            initial_window_origin(Some((20, -30)), work, 400, 300, 16),
            (4, -46)
        );
        // 居中：外框 432×332 在 1000×800 工作区里的左上角。
        assert_eq!(initial_window_origin(None, work, 400, 300, 16), (384, 284));
    }

    #[test]
    fn user_event_downcasts_owned_and_borrowed() {
        let mut event = UserEvent::new(7u32);
        assert_eq!(event.downcast_ref::<u32>(), Some(&7));
        *event.downcast_mut::<u32>().expect("mutable") = 9;
        assert_eq!(event.into_inner::<u32>().expect("owned"), 9);

        let event = UserEvent::new("text".to_owned());
        assert!(event.downcast_ref::<u32>().is_none());
        assert!(event.into_inner::<u32>().is_err());
    }

    #[test]
    fn dispatcher_queues_events_across_threads() {
        let queue = Arc::new(Mutex::new(VecDeque::new()));
        let dispatcher = Dispatcher {
            window: WindowId(0),
            queue: Arc::downgrade(&queue),
        };
        dispatcher.post("first".to_owned());
        let worker = dispatcher.clone();
        std::thread::spawn(move || worker.post(42u32))
            .join()
            .expect("worker");

        let mut queue = queue.lock().expect("queue");
        assert_eq!(queue.len(), 2);
        let first = queue.pop_front().expect("first");
        assert_eq!(first.into_inner::<String>().expect("string"), "first");
        let second = queue.pop_front().expect("second");
        assert_eq!(second.into_inner::<u32>().expect("number"), 42);
    }

    #[test]
    fn resize_hit_uses_the_matching_size_cursor() {
        assert_eq!(resize_cursor_kind(HTLEFT), Some(CursorKind::SizeEw));
        assert_eq!(resize_cursor_kind(HTRIGHT), Some(CursorKind::SizeEw));
        assert_eq!(resize_cursor_kind(HTTOP), Some(CursorKind::SizeNs));
        assert_eq!(resize_cursor_kind(HTBOTTOM), Some(CursorKind::SizeNs));
        assert_eq!(resize_cursor_kind(HTTOPLEFT), Some(CursorKind::SizeNwse));
        assert_eq!(
            resize_cursor_kind(HTBOTTOMRIGHT),
            Some(CursorKind::SizeNwse)
        );
        assert_eq!(resize_cursor_kind(HTTOPRIGHT), Some(CursorKind::SizeNesw));
        assert_eq!(resize_cursor_kind(HTBOTTOMLEFT), Some(CursorKind::SizeNesw));
        assert_eq!(resize_cursor_kind(HTCLIENT), None);
        assert_eq!(resize_cursor_kind(HTCAPTION), None);
    }

    #[test]
    fn opacity_is_clamped_and_rounded() {
        assert_eq!(opacity_byte(-1.0), 0);
        assert_eq!(opacity_byte(0.0), 0);
        assert_eq!(opacity_byte(0.5), 128);
        assert_eq!(opacity_byte(1.0), 255);
        assert_eq!(opacity_byte(2.0), 255);
    }

    #[test]
    fn window_minimum_size_defaults_to_initial_size() {
        let options = WindowOptions {
            size: (480.0, 320.0),
            ..WindowOptions::default()
        };
        assert_eq!(options.minimum_size(), (480.0, 320.0));
        assert_eq!(options.initial_size(), (480.0, 320.0));
    }

    #[test]
    fn window_minimum_size_can_be_set_per_axis() {
        let options = WindowOptions {
            size: (480.0, 320.0),
            minimum_width: Some(360.0),
            minimum_height: None,
            ..WindowOptions::default()
        };
        assert_eq!(options.minimum_size(), (360.0, 320.0));
        assert_eq!(options.initial_size(), (480.0, 320.0));
    }

    #[test]
    fn window_initial_size_is_never_below_minimum() {
        let options = WindowOptions {
            size: (300.0, 200.0),
            minimum_width: Some(540.0),
            minimum_height: Some(580.0),
            ..WindowOptions::default()
        };
        assert_eq!(options.initial_size(), (540.0, 580.0));
    }

    #[test]
    fn resize_hit_maps_to_window_edges() {
        let top_left = resize_edges(HTTOPLEFT).expect("左上");
        assert!(top_left.left && top_left.top && !top_left.right && !top_left.bottom);
        let bottom_right = resize_edges(HTBOTTOMRIGHT).expect("右下");
        assert!(
            !bottom_right.left && bottom_right.right && !bottom_right.top && bottom_right.bottom
        );
        let left = resize_edges(HTLEFT).expect("左边");
        assert!(left.left && !left.right && !left.top && !left.bottom);
        assert!(resize_edges(HTCLIENT).is_none());
        assert!(resize_edges(HTCAPTION).is_none());
    }

    #[test]
    fn resize_hit_test_covers_edges_and_corners() {
        let (width, height, border) = (800.0, 600.0, 6.0);
        assert_eq!(
            resize_hit_test(2.0, 2.0, width, height, border),
            Some(HTTOPLEFT)
        );
        assert_eq!(
            resize_hit_test(798.0, 2.0, width, height, border),
            Some(HTTOPRIGHT)
        );
        assert_eq!(
            resize_hit_test(2.0, 598.0, width, height, border),
            Some(HTBOTTOMLEFT)
        );
        assert_eq!(
            resize_hit_test(798.0, 598.0, width, height, border),
            Some(HTBOTTOMRIGHT)
        );
        assert_eq!(
            resize_hit_test(2.0, 300.0, width, height, border),
            Some(HTLEFT)
        );
        assert_eq!(
            resize_hit_test(798.0, 300.0, width, height, border),
            Some(HTRIGHT)
        );
        assert_eq!(
            resize_hit_test(400.0, 2.0, width, height, border),
            Some(HTTOP)
        );
        assert_eq!(
            resize_hit_test(400.0, 598.0, width, height, border),
            Some(HTBOTTOM)
        );
        assert_eq!(resize_hit_test(400.0, 300.0, width, height, border), None);
    }

    #[test]
    fn wheel_prefers_the_innermost_scrollable_control() {
        let page = target(
            "page",
            ScrollAxis::Vertical,
            (0.0, 0.0, 800.0, 600.0),
            (794.0, 2.0, 4.0, 596.0),
        );
        let edit = target(
            "edit",
            ScrollAxis::Vertical,
            (100.0, 100.0, 300.0, 200.0),
            (394.0, 102.0, 4.0, 196.0),
        );
        let targets = [page, edit];

        let picked =
            innermost_scroll_target(targets.iter().rev(), 200.0, 150.0, ScrollAxis::Vertical)
                .expect("指针在内层控件里");
        assert_eq!(picked.name, "edit");

        let picked =
            innermost_scroll_target(targets.iter().rev(), 50.0, 50.0, ScrollAxis::Vertical)
                .expect("指针只在外层页面里");
        assert_eq!(picked.name, "page");
    }

    #[test]
    fn wheel_over_inner_scrollbar_goes_to_the_inner_control() {
        let page = target(
            "page",
            ScrollAxis::Vertical,
            (0.0, 0.0, 800.0, 600.0),
            (794.0, 2.0, 4.0, 596.0),
        );
        // 内层滚动条轨道故意放在控件矩形之外，只能靠轨道命中。
        let edit = target(
            "edit",
            ScrollAxis::Vertical,
            (100.0, 100.0, 300.0, 200.0),
            (402.0, 102.0, 4.0, 196.0),
        );
        let targets = [page, edit];

        let picked =
            innermost_scroll_target(targets.iter().rev(), 404.0, 150.0, ScrollAxis::Vertical)
                .expect("指针在内层滚动条上");
        assert_eq!(picked.name, "edit");
    }

    #[test]
    fn wheel_without_matching_axis_is_left_to_the_caller() {
        let edit = target(
            "edit",
            ScrollAxis::Vertical,
            (100.0, 100.0, 300.0, 200.0),
            (394.0, 102.0, 4.0, 196.0),
        );
        let targets = [edit];

        assert!(
            innermost_scroll_target(targets.iter().rev(), 200.0, 150.0, ScrollAxis::Horizontal)
                .is_none()
        );
    }
}
