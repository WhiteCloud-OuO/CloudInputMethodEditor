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
//!     fn view(&mut self, ctx: &Context) -> cloudime_render::Document {
//!         let (width, height) = ctx.size();
//!         cloudime_render::Document::empty(width, height)
//!     }
//! }
//!
//! run_native(WindowOptions::default(), Demo)?;
//! ```

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use cloudime_render::{
    Color, Document, Element, FontSlot, HitShape, Pixmap, Region, ScrollAxis, ScrollHandle,
    ScrollTarget, Shadow, TextBox, TextBoxScroll,
};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, ClientToScreen, DIB_RGB_COLORS, EndPaint,
    HDC, InvalidateRect, PAINTSTRUCT, SRCCOPY, ScreenToClient, StretchDIBits, UpdateWindow,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForSystem, GetDpiForWindow,
    SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CS_DBLCLKS, CreateWindowExW, DefWindowProcW, DestroyWindow,
    DispatchMessageW, GWL_EXSTYLE, GetClientRect, GetMessageW, GetWindowLongPtrW, GetWindowRect,
    HTCAPTION, HTCLIENT, HTTRANSPARENT, IDC_ARROW, IsIconic, IsWindowVisible, IsZoomed, KillTimer,
    LoadCursorW, MA_NOACTIVATE, MINMAXINFO, MSG, PostMessageW, PostQuitMessage,
    RegisterWindowMessageW, SC_MOVE, SC_SIZE, SIZE_MINIMIZED, SW_HIDE, SW_MAXIMIZE, SW_MINIMIZE,
    SW_RESTORE, SW_SHOW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOZORDER, SetForegroundWindow,
    SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage, WM_CAPTURECHANGED,
    WM_CHAR, WM_CLOSE, WM_DESTROY, WM_DPICHANGED, WM_ERASEBKGND, WM_GETMINMAXINFO, WM_KEYDOWN,
    WM_KEYUP, WM_KILLFOCUS, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_MOVE, WM_NCDESTROY, WM_NCHITTEST, WM_NCLBUTTONDBLCLK, WM_PAINT,
    WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETFOCUS, WM_SHOWWINDOW, WM_SIZE, WM_SYSCOMMAND, WM_TIMER,
    WNDCLASSEXW, WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOPMOST, WS_MAXIMIZEBOX,
    WS_MINIMIZEBOX, WS_OVERLAPPEDWINDOW, WS_POPUP,
};
use windows::core::{HSTRING, PCWSTR, Result, w};

use crate::RenderSettings;
use crate::layered;
use crate::monitor;
use crate::painter::{Painter, SharedPainter};
use crate::text_edit::{
    ScrollInfo, TextHostWindow, WM_TEXT_CHANGED, WM_TEXT_FOCUS, WM_TEXT_KEY, WM_TEXT_SCROLL,
    WM_TEXT_WHEEL,
};
use crate::window::module_handle;
use crate::window_class::WindowClass;

mod tray;

use crate::mask::{MaskWindow, WindowMask};
use tray::TrayIcon;
pub use tray::{TrayEvent, TrayMenuItem, TrayOptions};

/// 托盘图标的回调消息。
const WM_TRAY_ICON: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 0x50;

/// 让辅助窗口把滚轮转给自己滚动条的消息（`lparam` 是 `f32` 的位模式）。
const WM_SCROLL_BY: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 0x51;

/// `Document.animating` 时每 16ms 触发一次的动画定时器。
const ANIMATION_TIMER_ID: usize = 1;

/// 滚轮平滑动画时长；每帧由 `ANIMATION_TIMER_ID` 推进。
const SCROLL_ANIMATION: Duration = Duration::from_millis(140);

thread_local! {
    /// 同一个 UI 线程上所有应用窗口，按 HWND 找；窗口过程只碰自己那块。
    static WINDOWS: RefCell<HashMap<isize, Rc<RefCell<AppWindow>>>> = RefCell::new(HashMap::new());

    /// 在窗口过程里新开的窗口先登记，等这一帧的借用结束再 `ShowWindow`（避免同步焦点消息重入）。
    static PENDING_SHOW: RefCell<Vec<isize>> = const { RefCell::new(Vec::new()) };
}

static CLASS: WindowClass = WindowClass::new();

/// 窗口边框。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Decorations {
    /// 系统边框、标题栏和任务栏项（缺省）。
    #[default]
    System,

    /// 无边框：窗口内容完全自绘，可配合阴影与圆角。
    None,
}

/// 独立窗口的创建参数。尺寸单位是逻辑点（96 DPI 下的像素）。
#[derive(Debug, Clone)]
pub struct WindowOptions {
    /// 窗口标题。
    pub title: String,

    /// 初始客户区尺寸（点）。
    pub size: (f32, f32),

    /// 最小客户区尺寸（点）；`None` = 不限制。
    pub min_size: Option<(f32, f32)>,

    /// 系统边框，还是完全自绘无边框。
    pub decorations: Decorations,

    /// 是否置顶；缺省 false。
    pub top_most: bool,

    /// 创建后默认不抢焦点（`WS_EX_NOACTIVATE` + 点击不激活）；缺省 false。
    ///
    /// 工具面板用：点击按钮时键盘焦点留在目标程序里。需要输入时用
    /// [`Context::set_no_activate`] 临时关掉，再自己 `SetForegroundWindow`。
    pub no_activate: bool,

    /// 是否允许用户拖动 / 缩放窗口；缺省 true。`false` 时忽略标题栏拖动与系统菜单移动。
    pub movable: bool,

    /// 无边框时是否在窗口外画一圈阴影；缺省 true。
    pub shadow: bool,

    /// 无边框时的圆角半径（点）；同时用于窗口阴影轮廓。
    pub corner_radius: f32,

    /// 自绘标题栏高度（点）；`Some` 时这一段空白可拖动、可双击最大化。
    ///
    /// 只有 `Decorations::None` 用；系统边框走系统标题栏。标题栏里的按钮区域仍算客户区，
    /// 所以在 `View::title_bar` 的按钮上点击不会被当成拖动。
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
            size: (800.0, 600.0),
            min_size: Some((320.0, 240.0)),
            decorations: Decorations::System,
            top_most: false,
            no_activate: false,
            movable: true,
            shadow: true,
            corner_radius: 12.0,
            caption_height: None,
            tray: None,
            mask: None,
            render_settings: RenderSettings::default(),
        }
    }
}

/// 独立窗口里的一次输入 / 尺寸变化。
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

    /// `View::text_edit` 的文本变化；`name` 是控件名。
    TextChanged { name: String, text: String },

    /// `View::text_edit` 获得 / 失去焦点。
    TextFocusChanged { name: String, focused: bool },

    /// 焦点在 `View::text_edit` 里时按下按键（按键由 RichEdit 宿主接收）。
    TextKey {
        name: String,
        vk: u32,
        modifiers: u8,
    },

    /// 托盘图标事件。
    Tray(TrayEvent),

    /// 窗口获得 / 失去焦点。
    Focused(bool),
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
    size: (f32, f32),
    dpi: u32,
    hwnd: HWND,
    /// 上一帧的命中区域；`update` 里给辅助窗口定位用。
    regions: Vec<Region>,
    /// 内容区四周的阴影留白（客户区像素）。
    margin: i32,
    close: Cell<bool>,
    command: Cell<Option<WindowCommand>>,
    focus_text: Cell<Option<&'static str>>,
    mask: Cell<Option<WindowMask>>,
    painter: SharedPainter,
}

impl Context {
    /// 这一帧要处理的事件。
    pub fn events(&self) -> &[AppEvent] {
        &self.events
    }

    /// 客户区尺寸（点）。
    pub fn size(&self) -> (f32, f32) {
        self.size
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
        self.painter
            .borrow_mut()
            .as_mut()
            .map(|painter| painter.measure_text(text, slot, size))
            .unwrap_or((0.0, 0.0))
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

    /// 把焦点交给某个文本编辑框（`region_name`）；这一帧同步宿主之后执行。
    pub fn focus_text(&self, name: &'static str) {
        self.focus_text.set(Some(name));
    }

    /// 窗口句柄（`SetForegroundWindow` 这类调用自己用）。
    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// 打开 / 关闭「不抢焦点」：`true` 时窗口加回 `WS_EX_NOACTIVATE`，点击不再激活它。
    ///
    /// 默认值来自 [`WindowOptions::no_activate`]；工具面板切到需要键盘输入的页时临时关掉，
    /// 离开时再打开。
    pub fn set_no_activate(&self, no_activate: bool) {
        self.command
            .set(Some(WindowCommand::SetNoActivate(no_activate)));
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

    /// 当前窗口蒙版。
    pub fn mask(&self) -> Option<WindowMask> {
        self.mask.get()
    }

    /// 设置窗口蒙版；`None` 关闭。`update` 返回后、这一帧贴图前生效。
    pub fn set_mask(&self, mask: Option<WindowMask>) {
        self.mask.set(mask);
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
        WINDOWS.with(|windows| windows.borrow_mut().insert(id.0, window));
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
        WINDOWS.with(|windows| {
            windows
                .borrow()
                .get(&self.0)
                .map(|window| window.borrow().shadow_margin)
        })
    }

    /// 让这块窗口重画一帧；`WM_PAINT` 会重新跑 `Application::update` / `view`。
    pub fn request_redraw(self) {
        if self.is_open() {
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd()), None, false);
            }
        }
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

/// 打开一个普通窗口并跑消息循环，直到所有窗口关闭。
///
/// 必须在主线程调用；窗口和 `cloud-ui` 的状态都在这个线程上，不能跨线程移动。
/// 用 [`Context::open_window`] 可以再开窗口，共用一个消息循环。
pub fn run_native<A>(options: WindowOptions, app: A) -> Result<()>
where
    A: Application + 'static,
{
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    // TSF / RichEdit 需要 STA；已经初始化成别的 apartment 时不让启动失败，窗口本身照常能跑。
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };

    let (hwnd, window) = create_window(options, Box::new(app), None)?;
    WINDOWS.with(|windows| windows.borrow_mut().insert(hwnd.0 as isize, window));
    let no_activate = with_window_value(hwnd, |window| window.no_activate).unwrap_or(false);
    unsafe {
        let _ = ShowWindow(
            hwnd,
            if no_activate {
                SW_SHOWNOACTIVATE
            } else {
                SW_SHOW
            },
        );
        if no_activate {
            // `SW_SHOWNOACTIVATE` 不会给分层窗口留下更新区，`UpdateWindow` 就什么都不画；
            // 手动标脏一次，首帧才会走 `WM_PAINT`。
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
        let _ = UpdateWindow(hwnd);
    }

    let mut message = MSG::default();
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.as_bool() {
        unsafe {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }

    WINDOWS.with(|windows| windows.borrow_mut().clear());
    PENDING_SHOW.with(|pending| pending.borrow_mut().clear());
    Ok(())
}

/// 应用 `View` 画的整窗背景色（第一个铺满文档的矩形）；没有就用上一帧 / 默认深色。
fn document_background(document: &Document) -> Option<Color> {
    match document.elements.first()? {
        Element::Rect {
            x,
            y,
            width,
            height,
            color,
            ..
        } if *x <= 0.0 && *y <= 0.0 && *width >= document.width && *height >= document.height => {
            Some(*color)
        }
        _ => None,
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

    let layered = options.decorations == Decorations::None;
    let shadow = layered && options.shadow;
    let dpi = near
        .map(|hwnd| unsafe { GetDpiForWindow(hwnd) })
        .unwrap_or_else(|| unsafe { GetDpiForSystem() })
        .max(96);
    let scale = dpi as f32 / 96.0;
    let content_width = (options.size.0 * scale).round().max(1.0) as i32;
    let content_height = (options.size.1 * scale).round().max(1.0) as i32;
    let shadow_margin = if shadow {
        (Shadow::panel().margin() * scale).round() as i32
    } else {
        0
    };

    let mut ex_style = WS_EX_APPWINDOW;
    let window_style = if layered {
        ex_style |= WS_EX_LAYERED;
        let mut style = WS_POPUP;
        if options.caption_height.is_some() {
            // 自绘标题栏要能最小化 / 最大化；不加 WS_THICKFRAME，避免系统边框和命中区。
            style |= WS_MINIMIZEBOX | WS_MAXIMIZEBOX;
        }
        style
    } else {
        WS_OVERLAPPEDWINDOW
    };
    if options.top_most {
        ex_style |= WS_EX_TOPMOST;
    }
    if options.no_activate {
        ex_style |= WS_EX_NOACTIVATE;
    }

    let mut rect = RECT {
        left: 0,
        top: 0,
        right: content_width,
        bottom: content_height,
    };
    let (width, height) = if layered {
        (
            content_width + shadow_margin * 2,
            content_height + shadow_margin * 2,
        )
    } else {
        unsafe { AdjustWindowRectEx(&mut rect, window_style, false, ex_style)? };
        (rect.right - rect.left, rect.bottom - rect.top)
    };
    let width = width.max(1);
    let height = height.max(1);
    let work = near.map_or_else(monitor::primary_work_area, monitor::work_area_of_window);
    let x = work.left + ((work.right - work.left - width) / 2).max(0);
    let y = work.top + ((work.bottom - work.top - height) / 2).max(0);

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

    let painter: SharedPainter = Rc::new(RefCell::new(None));
    Painter::configure(&painter, &options.render_settings);
    if layered && let Some(painter) = painter.borrow_mut().as_mut() {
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
        dpi,
        min_size: options.min_size,
        regions: Vec::new(),
        pressed_region: None,
        layered,
        shadow,
        shadow_margin,
        top_most: options.top_most,
        no_activate: options.no_activate,
        movable: options.movable,
        caption_height: options.caption_height,
        pending_command: None,
        edits: Vec::new(),
        retired: Vec::new(),
        tray,
        mask: options.mask,
        mask_window: None,
        corner_radius: options.corner_radius,
        last_pointer: None,
        scroll_targets: Vec::new(),
        scroll_animation: None,
        scroll_drag: None,
        slide_drag: None,
    }));
    window.borrow_mut().sync_mask(hwnd);
    Ok((hwnd, window))
}

struct AppWindow {
    app: Box<dyn Application>,
    painter: SharedPainter,
    events: Vec<AppEvent>,
    dpi: u32,
    min_size: Option<(f32, f32)>,
    regions: Vec<Region>,
    pressed_region: Option<String>,
    layered: bool,
    shadow: bool,
    shadow_margin: i32,
    top_most: bool,
    /// 当前是否 `WS_EX_NOACTIVATE`（工具面板默认不抢焦点）。
    no_activate: bool,
    /// 是否允许用户拖动 / 缩放窗口。
    movable: bool,
    caption_height: Option<f32>,
    pending_command: Option<WindowCommand>,
    edits: Vec<EditHost>,
    /// 已经从 document 里消失、但还没析构的宿主；等窗口借用结束再 drop。
    retired: Vec<EditHost>,
    tray: Option<Rc<TrayIcon>>,
    /// 当前蒙版配置；`None` 时蒙版窗保留但隐藏。
    mask: Option<WindowMask>,
    mask_window: Option<MaskWindow>,
    corner_radius: f32,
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
/// 或多行编辑框宿主排版后的滚动范围；偏移写到哪由 `edit` 决定。
#[derive(Clone)]
struct ShellScrollTarget {
    target: ScrollTarget,

    /// 多行编辑框：偏移要经过 RichEdit 宿主；`None` = 直接写 `target.handle`。
    edit: Option<EditScrollOwner>,
}

/// 多行编辑框的滚动偏移写成 RichEdit 的滚动位置。
#[derive(Clone)]
struct EditScrollOwner {
    host: Rc<TextHostWindow>,

    /// RichEdit 滚动范围起点；`target.handle` 存的是 `value - min`。
    min: f32,
}

/// 滚轮平滑动画；按 ease-out 从 `from` 追到 `to`。
struct ScrollAnimation {
    target: ShellScrollTarget,
    from: f32,
    to: f32,
    started: Instant,
}

impl ShellScrollTarget {
    fn from_document(target: ScrollTarget) -> Self {
        Self { target, edit: None }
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

    /// 写入偏移；多行编辑框同时通过宿主滚动 RichEdit。
    fn set_offset(&self, offset: f32) {
        let offset = offset.clamp(0.0, self.target.max);
        self.target.handle.set(offset);
        if let Some(edit) = &self.edit {
            edit.apply(self.target.axis, offset, self.target.max);
        }
    }

    /// 滚轮一格后的偏移；`delta` 正数向上滚。
    fn wheel_offset(&self, delta: f32) -> f32 {
        (self.target.handle.get() - delta * self.target.step).clamp(0.0, self.target.max)
    }
}

impl EditScrollOwner {
    /// 把偏移写成 RichEdit 的滚动位置；只动这条轴，另一条轴保持原值。
    fn apply(&self, axis: ScrollAxis, offset: f32, max: f32) {
        let value = self.min + offset.clamp(0.0, max);
        if !(0.0..=i32::MAX as f32).contains(&value) {
            return;
        }
        let value = value.round() as i32;
        let (horizontal, vertical) = self.host.scroll_info();
        let (x, y) = match axis {
            ScrollAxis::Horizontal => (value, vertical.pos),
            ScrollAxis::Vertical => (horizontal.pos, value),
        };
        self.host.set_scroll(x, y);
    }
}

/// 一次滚动条拖拽：几何用按下时的快照，指针移动只换偏移。
struct ScrollDrag {
    target: ShellScrollTarget,
    grab: f32,
}

/// 一个 `View::text_edit` 对应的 RichEdit 宿主。
struct EditHost {
    name: String,
    host: Rc<TextHostWindow>,
    colors: EditColors,
    /// 数字输入模式；变化时重建宿主以重新决定是否建 TSF。
    numeric_mode: bool,
    /// 最近一次排版后的滚动范围（多行编辑框滚轮 / 宿主让位用）。
    h_scroll: TextBoxScroll,
    v_scroll: TextBoxScroll,
}

/// 宿主建窗时用的颜色；主题切换后颜色对不上就重建宿主。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct EditColors {
    background: u32,
    text: u32,
    selection: u32,
    selection_text: u32,
    caret: u32,
}

/// 一帧里一个编辑框的只读描述；sync 时不用反复借用 `Document`。
struct EditSpec {
    path: Vec<usize>,
    name: String,
    text: String,
    font: FontSlot,
    font_name: Option<String>,
    size: Option<f32>,
    fill: Option<Color>,
    text_color: Option<Color>,
    selection_background: Option<Color>,
    selection_color: Option<Color>,
    caret_color: Option<Color>,
    font_flag: u8,
    read_only: bool,
    numeric_mode: bool,
    deselect_on_blur: bool,
    passkey: bool,
    multiline: bool,
    auto_line_wrap: bool,
    line_spacing: u16,
    x: f32,
    y: f32,
    clip: Option<(f32, f32, f32, f32)>,
    visible: bool,
}

fn edit_specs(document: &Document) -> Vec<EditSpec> {
    let mut specs = Vec::new();
    for placement in document.text_edits() {
        let Some(Element::TextEdit(edit)) = document.element_at_path(&placement.path) else {
            continue;
        };
        if edit.region_name.is_empty() {
            continue;
        }
        specs.push(EditSpec {
            path: placement.path.clone(),
            name: edit.region_name.clone(),
            text: edit.text.clone(),
            font: edit.font,
            font_name: edit.font_name.clone(),
            size: edit.size,
            fill: edit.fill,
            text_color: edit.text_color,
            selection_background: edit.selection_background,
            selection_color: edit.selection_color,
            caret_color: edit.caret_color,
            font_flag: edit.font_flag,
            read_only: edit.read_only,
            numeric_mode: edit.numeric_mode,
            deselect_on_blur: edit.deselect_on_blur,
            passkey: edit.passkey,
            multiline: false,
            auto_line_wrap: false,
            line_spacing: 0,
            x: placement.x,
            y: placement.y,
            clip: placement.clip,
            visible: placement.visible,
        });
    }
    for placement in document.text_boxes() {
        let Some(Element::TextBox(edit)) = document.element_at_path(&placement.path) else {
            continue;
        };
        if edit.region_name.is_empty() {
            continue;
        }
        specs.push(EditSpec {
            path: placement.path.clone(),
            name: edit.region_name.clone(),
            text: edit.text.clone(),
            font: edit.font,
            font_name: edit.font_name.clone(),
            size: edit.size,
            fill: edit.fill,
            text_color: edit.text_color,
            selection_background: edit.selection_background,
            selection_color: edit.selection_color,
            caret_color: edit.caret_color,
            font_flag: edit.font_flag,
            read_only: edit.read_only,
            numeric_mode: false,
            deselect_on_blur: edit.deselect_on_blur,
            passkey: false,
            multiline: true,
            auto_line_wrap: edit.auto_line_wrap,
            line_spacing: edit.line_spacing,
            x: placement.x,
            y: placement.y,
            clip: placement.clip,
            visible: placement.visible,
        });
    }
    specs
}

/// RichEdit 内部用 `\r\n` 存换行、应用文本可能只有 `\n`：比较前统一，
/// 避免每帧都 `set_text` 把滚动位置和插入点重置掉。
fn same_text(left: &str, right: &str) -> bool {
    left.replace("\r\n", "\n") == right.replace("\r\n", "\n")
}

/// RichEdit 的滚动范围转成渲染器画滚动条用的状态。
fn scroll_state(info: ScrollInfo) -> TextBoxScroll {
    let min = info.min.max(0) as u64;
    let page = info.page.max(0) as u64;
    let extent = info.max.max(info.min) as u64;
    let max = extent.saturating_sub(page).max(min);
    let value = (info.pos.max(info.min) as u64).clamp(min, max);
    TextBoxScroll {
        min,
        max,
        value,
        page,
        visible: max > min,
    }
}

impl AppWindow {
    fn push(&mut self, hwnd: HWND, event: AppEvent) {
        self.events.push(event);
        self.redraw(hwnd);
    }

    /// 重画一帧；滚动条拖拽只改共享句柄，不往应用派鼠标事件。
    fn redraw(&self, hwnd: HWND) {
        unsafe {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }

    /// 指针落在哪条滚动条的轨道上（从后往前找，和命中测试顺序一致）。
    fn scroll_target_at(&self, x: f32, y: f32) -> Option<ShellScrollTarget> {
        self.scroll_targets
            .iter()
            .rev()
            .find(|target| target.contains(x, y) && target.hits_track(x, y))
            .cloned()
    }

    /// 滚轮只滚纵向：指针压在列表 / 可滚动页面 / 多行编辑框上就返回它。
    fn scroll_target_for_wheel(&self, x: f32, y: f32) -> Option<ShellScrollTarget> {
        self.scroll_targets
            .iter()
            .rev()
            .find(|target| target.axis() == ScrollAxis::Vertical && target.contains(x, y))
            .cloned()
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

    fn paint(&mut self, hwnd: HWND, hdc: HDC) {
        let mut rect = RECT::default();
        unsafe {
            let _ = GetClientRect(hwnd, &mut rect);
        }
        let margin = self.margin(hwnd);
        let zoomed = is_zoomed(hwnd);
        let width = ((rect.right - rect.left) - margin * 2).max(1);
        let height = ((rect.bottom - rect.top) - margin * 2).max(1);
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        let scale = dpi as f32 / 96.0;
        let mut ctx = Context {
            events: std::mem::take(&mut self.events),
            size: (width as f32 / scale, height as f32 / scale),
            dpi,
            hwnd,
            regions: self.regions.clone(),
            margin,
            close: Cell::new(false),
            command: Cell::new(None),
            focus_text: Cell::new(None),
            mask: Cell::new(self.mask),
            painter: self.painter.clone(),
        };
        let edit_hosts = self
            .edits
            .iter()
            .map(|edit| edit.host.clone())
            .collect::<Vec<_>>();
        let followers = self
            .mask_window
            .as_ref()
            .map(|window| window.hwnd())
            .into_iter()
            .collect::<Vec<_>>();
        let current = crate::current::enter(
            hwnd,
            self.painter.clone(),
            self.top_most,
            edit_hosts,
            followers,
        );
        self.app.update(&mut ctx);
        let mut document = self.app.view(&ctx);
        // 这一帧的滚动条几何交给窗口壳，鼠标拖拽 / 滚轮直接用。
        self.scroll_targets = document
            .scroll_targets
            .iter()
            .cloned()
            .map(ShellScrollTarget::from_document)
            .collect();
        crate::current::set_background(document_background(&document));
        drop(current);
        if ctx.close.get() {
            self.pending_command = Some(WindowCommand::Close);
        }
        if let Some(command) = ctx.command.get() {
            self.pending_command = Some(command);
        }
        self.regions = document.regions.clone();
        self.mask = ctx.mask.get();
        self.sync_text_edits(hwnd, &mut document, dpi);
        if let Some(name) = ctx.focus_text.take() {
            self.focus_edit(name);
        }
        self.sync_mask(hwnd);
        if self.layered {
            let shadow = (self.shadow && !zoomed).then_some(Shadow::panel());
            if let Some(rendered) = self.painter.borrow_mut().as_mut().and_then(|painter| {
                painter.render_document(&document, dpi, shadow.is_some(), false)
            }) {
                let mut window_rect = RECT::default();
                unsafe {
                    let _ = GetWindowRect(hwnd, &mut window_rect);
                }
                // 位图已经包含阴影白边，`UpdateLayeredWindow` 的目标点是窗口左上角；
                // 传内容区坐标会每帧把窗口往右下挪一个白边宽度。
                let position = (window_rect.left, window_rect.top);
                if let Err(error) = layered::present(hwnd, &rendered.rendered.pixmap, position, 255)
                {
                    tracing::warn!(%error, "无边框窗口贴图失败");
                }
            }
        } else if let Some(rendered) = self
            .painter
            .borrow_mut()
            .as_mut()
            .and_then(|painter| painter.render_document(&document, dpi, false, true))
        {
            blit(hdc, &rendered.rendered.pixmap, width, height);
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
        if self.layered && !is_zoomed(hwnd) {
            self.shadow_margin
        } else {
            0
        }
    }

    /// 让蒙版窗跟住内容区、可见性和层级；主窗口隐藏 / 最小化时一起收起。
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
        let radius = if self.layered && !is_zoomed(hwnd) {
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

    /// 主窗口隐藏 / 最小化时，把不会自动跟着收起的顶层宿主和蒙版一起藏掉。
    fn hide_owned(&mut self) {
        for edit in &self.edits {
            edit.host.show(false);
        }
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
            focus_text: Cell::new(None),
            mask: Cell::new(self.mask),
            painter: self.painter.clone(),
        };
        let edit_hosts = self
            .edits
            .iter()
            .map(|edit| edit.host.clone())
            .collect::<Vec<_>>();
        let followers = self
            .mask_window
            .as_ref()
            .map(|window| window.hwnd())
            .into_iter()
            .collect::<Vec<_>>();
        let current = crate::current::enter(
            hwnd,
            self.painter.clone(),
            self.top_most,
            edit_hosts,
            followers,
        );
        self.app.update(&mut ctx);
        drop(current);
        if ctx.close.get() {
            self.pending_command = Some(WindowCommand::Close);
        }
        if let Some(command) = ctx.command.get() {
            self.pending_command = Some(command);
        }
        self.mask = ctx.mask.get();
        self.sync_mask(hwnd);
    }

    fn set_dpi(&mut self, hwnd: HWND, dpi: u32) {
        self.dpi = dpi;
        if self.layered {
            self.shadow_margin = if self.shadow {
                (Shadow::panel().margin() * dpi as f32 / 96.0).round() as i32
            } else {
                0
            };
        }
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

    /// 按当前 `Document` 摆放 / 增删 RichEdit 宿主（`View::text_edit` / `text_box`）。
    /// 把焦点交给名字匹配的文本宿主。
    fn focus_edit(&self, name: &str) {
        if let Some(edit) = self.edits.iter().find(|edit| edit.name == name) {
            edit.host.focus();
        }
    }

    fn sync_text_edits(&mut self, hwnd: HWND, document: &mut Document, dpi: u32) {
        let visible = unsafe { IsWindowVisible(hwnd).as_bool() };
        // 蒙版在上面时不要再把宿主抬到蒙版之上，否则每帧 z-order 来回切会让编辑框背景闪。
        let masked = self.mask.is_some_and(|mask| mask.color.a > 0);
        let scale = dpi as f32 / 96.0;
        let offset = self.margin(hwnd);
        let specs = edit_specs(document);
        let mut old = std::mem::take(&mut self.edits);
        let mut next = Vec::new();
        for spec in specs {
            let (family, size, colors) = self.edit_settings(&spec);
            let (host, created, previous) = match old.iter().position(|item| {
                item.name == spec.name
                    && item.colors == colors
                    && item.numeric_mode == spec.numeric_mode
            }) {
                Some(index) => {
                    let item = old.swap_remove(index);
                    (item.host, false, (item.h_scroll, item.v_scroll))
                }
                None => match self.create_text_host(hwnd, &spec, family, size, colors, dpi) {
                    Some(host) => (
                        host,
                        true,
                        (TextBoxScroll::default(), TextBoxScroll::default()),
                    ),
                    None => continue,
                },
            };
            let desired = if spec.numeric_mode {
                crate::text_edit::numeric::normalize(&spec.text)
            } else {
                Some(spec.text.clone())
            };
            if let Some(desired) = desired
                && !same_text(&host.text_string(), &desired)
            {
                host.set_text(&desired);
            }
            if created
                && spec.multiline
                && let Some(Element::TextBox(edit)) = document.element_at_path(&spec.path)
            {
                // 多行 RichEdit 要先 OnTxInPlaceActivate 才会排版；先用初始文本区让它排一次。
                let (_, _, width, height) = edit.edit_rect();
                let _ = host.set_bounds(
                    0,
                    0,
                    (width * scale).round().max(1.0) as i32,
                    (height * scale).round().max(1.0) as i32,
                    !masked,
                );
                host.ensure_layout();
            }
            if !visible || !spec.visible {
                host.show(false);
                next.push(EditHost {
                    name: spec.name.clone(),
                    host,
                    colors,
                    numeric_mode: spec.numeric_mode,
                    h_scroll: TextBoxScroll::default(),
                    v_scroll: TextBoxScroll::default(),
                });
                continue;
            }
            // 上一帧的滚动条可见性决定宿主让出多少：先套用，`edit_rect` 才会把滚动条区域
            // 排除在外；否则宿主窗口会盖住滚动条，点击落到 RichEdit 上而不是窗口壳。
            if spec.multiline
                && let Some(Element::TextBox(edit)) = document.element_at_path_mut(&spec.path)
            {
                edit.h_scroll = previous.0;
                edit.v_scroll = previous.1;
            }
            let (x, y, width, height) = match document.element_at_path(&spec.path) {
                Some(Element::TextEdit(edit)) => edit.edit_rect(),
                Some(Element::TextBox(edit)) => edit.edit_rect(),
                _ => {
                    host.show(false);
                    next.push(EditHost {
                        name: spec.name.clone(),
                        host,
                        colors,
                        numeric_mode: spec.numeric_mode,
                        h_scroll: TextBoxScroll::default(),
                        v_scroll: TextBoxScroll::default(),
                    });
                    continue;
                }
            };
            let mut left = spec.x + x;
            let mut top = spec.y + y;
            let mut right = left + width;
            let mut bottom = top + height;
            if let Some((clip_x, clip_y, clip_width, clip_height)) = spec.clip {
                left = left.max(clip_x);
                top = top.max(clip_y);
                right = right.min(clip_x + clip_width);
                bottom = bottom.min(clip_y + clip_height);
                if right <= left || bottom <= top {
                    host.show(false);
                    next.push(EditHost {
                        name: spec.name.clone(),
                        host,
                        colors,
                        numeric_mode: spec.numeric_mode,
                        h_scroll: TextBoxScroll::default(),
                        v_scroll: TextBoxScroll::default(),
                    });
                    continue;
                }
            }
            let mut point = POINT {
                x: offset + (left * scale).round() as i32,
                y: offset + (top * scale).round() as i32,
            };
            unsafe {
                let _ = ClientToScreen(hwnd, &mut point);
            }
            let width = ((right - left) * scale).round().max(1.0) as i32;
            let height = ((bottom - top) * scale).round().max(1.0) as i32;
            let changed = host.set_bounds(point.x, point.y, width, height, !masked);
            let shown = host.show(true);
            if changed || shown {
                host.refresh();
            }
            if !masked {
                host.raise();
            }
            let (h_scroll, v_scroll) = if spec.multiline {
                // 宿主排完版才知道真实滚动范围；写回 Document，渲染器下一帧画滚动条。
                let (horizontal, vertical) = host.scroll_info();
                let h_scroll = if spec.auto_line_wrap {
                    TextBoxScroll::default()
                } else {
                    scroll_state(horizontal)
                };
                let v_scroll = scroll_state(vertical);
                if let Some(Element::TextBox(edit)) = document.element_at_path_mut(&spec.path) {
                    edit.h_scroll = h_scroll;
                    edit.v_scroll = v_scroll;
                }
                if let Some(Element::TextBox(edit)) = document.element_at_path(&spec.path) {
                    self.push_text_box_scroll_targets(&spec, edit, &host);
                }
                (h_scroll, v_scroll)
            } else {
                (TextBoxScroll::default(), TextBoxScroll::default())
            };
            next.push(EditHost {
                name: spec.name.clone(),
                host,
                colors,
                numeric_mode: spec.numeric_mode,
                h_scroll,
                v_scroll,
            });
        }
        self.edits = next;
        // 动画指向的编辑框宿主已不在这一帧：直接停掉，别再往旧宿主写滚动位置。
        let stale = self
            .scroll_animation
            .as_ref()
            .and_then(|animation| animation.target.edit.as_ref())
            .is_some_and(|owner| {
                !self
                    .edits
                    .iter()
                    .any(|edit| edit.host.hwnd() == owner.host.hwnd())
            });
        if stale {
            self.scroll_animation = None;
        }
        // 不在这一帧里的旧宿主先寄存，等 `paint` 的借用结束再析构（析构会碰 TSF / 焦点）。
        self.retired.append(&mut old);
    }

    /// 多行编辑框的两条滚动条登记到窗口壳；几何用文档坐标，范围用 `TextBoxScroll`。
    fn push_text_box_scroll_targets(
        &mut self,
        spec: &EditSpec,
        edit: &TextBox,
        host: &Rc<TextHostWindow>,
    ) {
        for axis in [ScrollAxis::Vertical, ScrollAxis::Horizontal] {
            let scroll = edit.scroll(axis);
            if !scroll.visible || scroll.max <= scroll.min {
                continue;
            }
            let (bx, by, bw, bh) = edit.bar_rect(axis);
            let (tx, ty, tw, th) = edit.thumb_rect(axis);
            self.scroll_targets.push(ShellScrollTarget {
                target: ScrollTarget {
                    name: spec.name.clone(),
                    axis,
                    area: (spec.x, spec.y, edit.width, edit.height),
                    track: (spec.x + bx, spec.y + by, bw, bh),
                    thumb: (spec.x + tx, spec.y + ty, tw, th),
                    max: (scroll.max - scroll.min) as f32,
                    step: (scroll.page.max(16) / 4).max(8) as f32,
                    smooth: axis == ScrollAxis::Vertical,
                    handle: ScrollHandle::new(scroll.value.saturating_sub(scroll.min) as f32),
                },
                edit: Some(EditScrollOwner {
                    host: host.clone(),
                    min: scroll.min as f32,
                }),
            });
        }
    }

    /// 滚轮落在多行编辑框上：宿主把 delta 转给窗口，这里平滑滚竖向文本。
    fn text_wheel(&mut self, hwnd: HWND, host_hwnd: HWND, delta: i32) {
        let Some(index) = self
            .edits
            .iter()
            .position(|edit| edit.host.hwnd() == host_hwnd)
        else {
            return;
        };
        let (name, host, scroll) = {
            let edit = &self.edits[index];
            (edit.name.clone(), edit.host.clone(), edit.v_scroll)
        };
        if !scroll.visible || scroll.max <= scroll.min {
            return;
        }
        let step = (scroll.page.max(16) / 4).max(8) as f32;
        let max = (scroll.max - scroll.min) as f32;
        let current = scroll.value.saturating_sub(scroll.min) as f32;
        let target = ShellScrollTarget {
            target: ScrollTarget {
                name,
                axis: ScrollAxis::Vertical,
                area: (0.0, 0.0, 0.0, 0.0),
                track: (0.0, 0.0, 0.0, 0.0),
                thumb: (0.0, 0.0, 0.0, 0.0),
                max,
                step,
                smooth: true,
                handle: ScrollHandle::new(current),
            },
            edit: Some(EditScrollOwner {
                host,
                min: scroll.min as f32,
            }),
        };
        self.start_scroll_animation(target, delta as f32 / 120.0);
        self.redraw(hwnd);
    }

    /// 编辑框宿主需要的字体与颜色（主题切换后颜色变了会触发重建宿主）。
    fn edit_settings(&self, spec: &EditSpec) -> (Option<String>, f32, EditColors) {
        let painter = self.painter.borrow();
        let (default_family, default_size, background, text, selection, selection_text) =
            match painter.as_ref() {
                Some(painter) => {
                    let (family, size) = painter.text_font(spec.font);
                    let (background, text) = painter.text_edit_colors();
                    let (selection, selection_text) = painter.text_edit_selection_colors();
                    (family, size, background, text, selection, selection_text)
                }
                None => (
                    None,
                    14.0,
                    Color::rgb(255, 255, 255),
                    Color::rgb(34, 34, 34),
                    Color::rgb(204, 232, 255),
                    Color::rgb(34, 34, 34),
                ),
            };
        let family = spec.font_name.clone().or(default_family);
        let size = spec.size.unwrap_or(default_size);
        let background = spec
            .fill
            .filter(|color| color.a == 255)
            .unwrap_or(background);
        let text = spec.text_color.unwrap_or(text);
        let selection = spec.selection_background.unwrap_or(selection);
        let selection_text = spec.selection_color.unwrap_or(selection_text);
        let caret = spec.caret_color.unwrap_or(text);
        (
            family,
            size,
            EditColors {
                background: colorref(background).0,
                text: colorref(text).0,
                selection: colorref(selection).0,
                selection_text: colorref(selection_text).0,
                caret: colorref(caret).0,
            },
        )
    }

    fn create_text_host(
        &self,
        owner: HWND,
        spec: &EditSpec,
        family: Option<String>,
        size: f32,
        colors: EditColors,
        dpi: u32,
    ) -> Option<Rc<TextHostWindow>> {
        let initial = if spec.numeric_mode {
            crate::text_edit::numeric::normalize(&spec.text).unwrap_or_default()
        } else {
            spec.text.clone()
        };
        TextHostWindow::create(
            owner,
            &initial,
            family.as_deref(),
            size,
            COLORREF(colors.background),
            COLORREF(colors.text),
            COLORREF(colors.selection),
            COLORREF(colors.selection_text),
            COLORREF(colors.caret),
            spec.font_flag,
            spec.read_only,
            spec.deselect_on_blur,
            spec.passkey,
            spec.numeric_mode,
            spec.multiline,
            false,
            spec.auto_line_wrap,
            spec.line_spacing,
            self.top_most,
            dpi,
        )
        .inspect_err(|error| tracing::warn!(%error, "独立窗口：建文本编辑宿主失败"))
        .ok()
    }

    /// 编辑框文本变了：把新文本交给应用。
    fn text_changed(&mut self, hwnd: HWND, host: HWND) {
        let found = self
            .edits
            .iter()
            .find(|edit| edit.host.hwnd() == host)
            .map(|edit| (edit.name.clone(), edit.host.text_string()));
        if let Some((name, text)) = found {
            self.push(hwnd, AppEvent::TextChanged { name, text });
        }
    }

    fn text_focus_changed(&mut self, hwnd: HWND, host: HWND, focused: bool) {
        let name = self
            .edits
            .iter()
            .find(|edit| edit.host.hwnd() == host)
            .map(|edit| edit.name.clone());
        if let Some(name) = name {
            self.push(hwnd, AppEvent::TextFocusChanged { name, focused });
        }
    }

    fn text_key_pressed(&mut self, hwnd: HWND, host: HWND, vk: u32, modifiers: u8) {
        let name = self
            .edits
            .iter()
            .find(|edit| edit.host.hwnd() == host)
            .map(|edit| edit.name.clone());
        if let Some(name) = name {
            self.push(
                hwnd,
                AppEvent::TextKey {
                    name,
                    vk,
                    modifiers,
                },
            );
        }
    }

    fn min_track_size(&self) -> Option<(i32, i32)> {
        let (width, height) = self.min_size?;
        let scale = self.dpi as f32 / 96.0;
        // 无边框窗口的阴影白边也算进窗口矩形里，不然「最小客户区」会少一圈。
        let margin = if self.layered {
            self.shadow_margin * 2
        } else {
            0
        };
        Some((
            (width * scale).round() as i32 + margin,
            (height * scale).round() as i32 + margin,
        ))
    }
}

unsafe extern "system" fn wndproc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            let hdc = unsafe { BeginPaint(hwnd, &mut paint) };
            let mut command = None;
            let mut retired = Vec::new();
            with_window(hwnd, |window| {
                window.paint(hwnd, hdc);
                command = window.pending_command.take();
                retired = std::mem::take(&mut window.retired);
            });
            unsafe {
                let _ = EndPaint(hwnd, &paint);
            }
            drop(retired);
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
        WM_SIZE => {
            let (width, height) = (loword(lparam.0), hiword(lparam.0));
            let minimized = wparam.0 == SIZE_MINIMIZED as usize;
            with_window(hwnd, |window| {
                let scale = window.dpi as f32 / 96.0;
                let margin = window.margin(hwnd);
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
                if let Some((width, height)) = window.min_track_size() {
                    let info = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
                    info.ptMinTrackSize.x = width;
                    info.ptMinTrackSize.y = height;
                }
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
        WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN | WM_RBUTTONUP => {
            let (x, y) = mouse_point(hwnd, lparam.0);
            let button = match message {
                WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK => MouseButton::Left,
                _ => MouseButton::Right,
            };
            let pressed = matches!(message, WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN);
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
                let slide = window.slide_drag.take().is_some();
                if scroll || slide {
                    window.redraw(hwnd);
                }
            });
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16 as f32 / 120.0;
            let (x, y) = wheel_point(hwnd, lparam.0);
            let mut consumed = false;
            with_window(hwnd, |window| {
                if let Some(target) = window.scroll_target_for_wheel(x, y) {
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
            let pressed = message == WM_KEYDOWN;
            let vk = wparam.0 as u32;
            with_window(hwnd, |window| {
                window.push(hwnd, AppEvent::Key { vk, pressed })
            });
            LRESULT(0)
        }
        WM_CHAR => {
            if let Some(text) = char::from_u32(wparam.0 as u32)
                && !text.is_control()
            {
                with_window(hwnd, |window| {
                    window.push(hwnd, AppEvent::Text(text.to_string()))
                });
            }
            LRESULT(0)
        }
        WM_SETFOCUS | WM_KILLFOCUS => {
            let focused = message == WM_SETFOCUS;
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
        WM_SYSCOMMAND => {
            let command = (wparam.0 & 0xFFF0) as u32;
            let movable = with_window_value(hwnd, |window| window.movable).unwrap_or(true);
            if !movable && (command == SC_MOVE || command == SC_SIZE) {
                LRESULT(0)
            } else {
                unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
            }
        }
        WM_NCHITTEST => {
            if layered(hwnd) {
                let mut point = POINT {
                    x: loword(lparam.0),
                    y: hiword(lparam.0),
                };
                unsafe {
                    let _ = ScreenToClient(hwnd, &mut point);
                }
                let scale = unsafe { GetDpiForWindow(hwnd) } as f32 / 96.0;
                let (margin, caption, movable) = with_window_value(hwnd, |window| {
                    (window.margin(hwnd), window.caption_height, window.movable)
                })
                .unwrap_or((0, None, true));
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
            } else {
                unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
            }
        }
        WM_NCLBUTTONDBLCLK => {
            let caption = with_window_value(hwnd, |window| {
                window.caption_height.is_some() && window.movable
            })
            .unwrap_or(false);
            if caption && wparam.0 as i32 == HTCAPTION as i32 {
                apply_window_command(hwnd, WindowCommand::ToggleMaximize);
                LRESULT(0)
            } else {
                unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
            }
        }
        WM_TEXT_CHANGED => {
            let host = HWND(wparam.0 as *mut _);
            with_window(hwnd, |window| window.text_changed(hwnd, host));
            LRESULT(0)
        }
        WM_TEXT_FOCUS => {
            let host = HWND(wparam.0 as *mut _);
            with_window(hwnd, |window| {
                window.text_focus_changed(hwnd, host, lparam.0 != 0)
            });
            LRESULT(0)
        }
        WM_TEXT_KEY => {
            let host = HWND(wparam.0 as *mut _);
            let key = (lparam.0 & 0xFFFF) as u32;
            let modifier = ((lparam.0 >> 16) & 0xFF) as u8;
            with_window(hwnd, |window| {
                window.text_key_pressed(hwnd, host, key, modifier)
            });
            LRESULT(0)
        }
        WM_TEXT_SCROLL => {
            // 多行编辑框内部滚动了：重新取滚动范围并重画。
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_TEXT_WHEEL => {
            // 编辑框宿主把滚轮转给窗口（文本区不在主窗口里），这里滚竖向文本。
            let host = HWND(wparam.0 as *mut _);
            let delta = lparam.0 as i32;
            with_window(hwnd, |window| window.text_wheel(hwnd, host, delta));
            LRESULT(0)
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
        WM_MOUSEACTIVATE => {
            // 工具面板（特殊字符输入器）点按钮时不能把焦点抢走，否则 SendInput 会打进自己这里。
            let no_activate = with_window_value(hwnd, |window| window.no_activate).unwrap_or(false);
            if no_activate {
                LRESULT(MA_NOACTIVATE as isize)
            } else {
                unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
            }
        }
        WM_CLOSE => {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            // 宿主析构会碰 TSF / 焦点，可能重入窗口过程；先摘出来，离开借用后再 drop。
            let state = WINDOWS
                .with(|windows| windows.borrow().get(&(hwnd.0 as isize)).cloned())
                .map(|window| {
                    let mut window = window.borrow_mut();
                    let mut retired = std::mem::take(&mut window.edits);
                    retired.append(&mut window.retired);
                    (retired, window.tray.take(), window.mask_window.take())
                });
            if let Some((retired, tray, mask)) = state {
                drop(retired);
                drop(tray);
                drop(mask);
            }
            LRESULT(0)
        }
        WM_NCDESTROY => {
            let empty = WINDOWS.with(|windows| {
                let mut windows = windows.borrow_mut();
                windows.remove(&(hwnd.0 as isize));
                windows.is_empty()
            });
            if empty {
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

fn layered(hwnd: HWND) -> bool {
    with_window_value(hwnd, |window| window.layered).unwrap_or(false)
}

fn colorref(color: Color) -> COLORREF {
    COLORREF(color.r as u32 | ((color.g as u32) << 8) | ((color.b as u32) << 16))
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

fn is_zoomed(hwnd: HWND) -> bool {
    unsafe { IsZoomed(hwnd).as_bool() }
}

/// Explorer 重启后会广播 `TaskbarCreated`，收到时重新注册托盘图标。
fn taskbar_created_message() -> u32 {
    static MESSAGE: OnceLock<u32> = OnceLock::new();
    *MESSAGE.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) })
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
        WindowCommand::Show => unsafe {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            } else {
                let _ = ShowWindow(hwnd, SW_SHOW);
            }
            let _ = SetForegroundWindow(hwnd);
        },
        WindowCommand::Hide => unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        },
        WindowCommand::Close => unsafe {
            let _ = DestroyWindow(hwnd);
        },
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
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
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

fn blit(hdc: HDC, pixmap: &Pixmap, width: i32, height: i32) {
    let mut pixels = Vec::with_capacity(pixmap.data().len());
    for pixel in pixmap.data().chunks_exact(4) {
        // `RenderSettings` 的独立窗口用不透明背景：丢掉 alpha，换成 GDI 的 BGRA。
        pixels.extend_from_slice(&[pixel[2], pixel[1], pixel[0], 255]);
    }
    let header = BITMAPINFOHEADER {
        biSize: core::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: pixmap.width() as i32,
        biHeight: -(pixmap.height() as i32),
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        ..Default::default()
    };
    let info = BITMAPINFO {
        bmiHeader: header,
        ..Default::default()
    };
    unsafe {
        let _ = StretchDIBits(
            hdc,
            0,
            0,
            width,
            height,
            0,
            0,
            pixmap.width() as i32,
            pixmap.height() as i32,
            Some(pixels.as_ptr().cast()),
            &info,
            DIB_RGB_COLORS,
            SRCCOPY,
        );
    }
}
