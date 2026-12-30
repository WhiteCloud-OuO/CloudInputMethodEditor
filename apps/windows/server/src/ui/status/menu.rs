//! 悬浮工具栏弹出菜单窗口：不抢焦点的分层弹出窗，内部是一块自绘面板（`SelfDrawingPanel`）。
//!
//! 样式照竖排候选窗口：主题背景 / 圆角 / 阴影，候选项字号与行高，高亮条是横向拉满的圆角矩形。
//! 鼠标停在菜单项上时高亮条从上一项滑到新项（约 150ms、cubic ease-out，与候选窗口鼠标选词的高亮滑动
//! 同一节奏）；鼠标移出菜单项就清掉高亮。窗口不激活（`WS_EX_NOACTIVATE`），不抢当前应用焦点：
//! 外面点击 / Esc / 上下方向键 / 回车靠菜单期间临时安装的 `WH_MOUSE_LL` / `WH_KEYBOARD_LL` 钩子处理，
//! 钩子只负责吞键并投消息，渲染与状态变更仍在窗口过程里做。

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_CONTROL, VK_DOWN, VK_ESCAPE,
    VK_LWIN, VK_MENU, VK_RETURN, VK_RWIN, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DefWindowProcW, HHOOK, HTCLIENT, HTTRANSPARENT, HWND_TOPMOST, IDC_ARROW,
    KBDLLHOOKSTRUCT, KillTimer, LoadCursorW, MA_NOACTIVATE, MSLLHOOKSTRUCT, PostMessageW, SW_HIDE,
    SW_SHOWNA, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetTimer, SetWindowPos, SetWindowsHookExW,
    ShowWindow, UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_APP, WM_KEYDOWN, WM_KEYUP,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE,
    WM_NCHITTEST, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_TIMER,
};
use windows::core::{PCWSTR, Result, w};

use cloud_ui::independent_window_template::IndependentWindowTemplate;
use cloud_ui::layered;
use cloud_ui::monitor;
use cloud_ui::painter::SharedPainter;
use cloud_ui::window_class::WindowClass;
use cloud_ui_render::{
    Document, Element, FontSlot, HighlightRect, HitRect, HitShape, Palette, Region, Rendered,
    SelfDrawingPanel,
};

const CLASS_NAME: PCWSTR = w!("CloudIMEToolsMenu");
static CLASS: WindowClass = WindowClass::new();

/// 与竖排候选窗口一致的面板内边距、行内上下留白与文字左边距（逻辑点）。
const PADDING: f32 = 8.0;
const ROW_PADDING: f32 = 4.0;
const TEXT_INSET: f32 = 8.0;
const MIN_WIDTH: f32 = 160.0;

/// 带勾选列的菜单项：打勾图标尺寸与和文字之间的间隔（逻辑点）。
const ICON_SIZE: f32 = 14.0;
const ICON_GAP: f32 = 6.0;

/// 选中项左侧的打勾图标（与设置页同一个 SVG）。
const CHECK_SVG: &str = include_str!("../../../../../../Images/SVG/打勾.svg");

/// 高亮条从上一项滑到新项的时长（毫秒）与重绘间隔，与候选窗口鼠标选词一致。
const SLIDE_MS: u64 = 150;
const FRAME_MS: u32 = 16;

/// 菜单窗口上的滑动定时器编号。
const TIMER_ID: usize = 1;

/// 菜单与光标之间的间隙（逻辑点）。
const GAP: f32 = 2.0;

/// 钩子投给菜单窗口的私有消息：收起；键盘动作（`wparam` 是虚拟键码）。
const WM_MENU_DISMISS: u32 = WM_APP + 10;
const WM_MENU_KEY: u32 = WM_APP + 11;

thread_local! {
    /// 本线程的弹出菜单窗口：HWND → 运行状态（`Weak`：由 [`PopupMenu`] 持有）。
    static MENUS: RefCell<HashMap<isize, Weak<MenuRuntime>>> = RefCell::new(HashMap::new());

    /// 当前打开着的菜单（钩子回调在同一线程上按它找窗口，`hide` 时清掉）。
    static ACTIVE: RefCell<Option<Rc<MenuRuntime>>> = const { RefCell::new(None) };
}

/// 菜单项：显示文字 + 选中后执行的动作；可带左侧打勾列。
pub(super) struct MenuEntry {
    label: String,
    action: Rc<dyn Fn()>,
    /// 左侧要画的 SVG 图标（目前只有选中项的打勾）。
    icon: Option<&'static str>,
    /// 是否预留左侧图标列：同一菜单里有勾选列时每一项都预留，保证文字左对齐。
    reserve_icon: bool,
}

impl MenuEntry {
    pub(super) fn new(label: impl Into<String>, action: impl Fn() + 'static) -> Self {
        Self {
            label: label.into(),
            action: Rc::new(action),
            icon: None,
            reserve_icon: false,
        }
    }

    /// 带左侧勾选列的菜单项：`checked` 为真画 [`CHECK_SVG`]，否则留空占位。
    pub(super) fn checked(
        label: impl Into<String>,
        action: impl Fn() + 'static,
        checked: bool,
    ) -> Self {
        Self {
            label: label.into(),
            action: Rc::new(action),
            icon: checked.then_some(CHECK_SVG),
            reserve_icon: true,
        }
    }
}

/// 弹出菜单窗口；由悬浮工具栏持有，选工具时弹在鼠标位置。
pub(super) struct PopupMenu {
    runtime: Rc<MenuRuntime>,
    _template: IndependentWindowTemplate,
}

impl PopupMenu {
    /// 建一个隐藏的弹出菜单窗口。失败返回 `Err`，工具按钮降级为不弹菜单。
    pub(super) fn new(painter: SharedPainter) -> Result<Self> {
        let template = IndependentWindowTemplate::new(
            &CLASS,
            CLASS_NAME,
            w!("云朵工具菜单"),
            wndproc,
            false,
            Some(unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default()),
        )?;
        template.set_top_most(true);
        let hwnd = template.hwnd();
        let runtime = Rc::new(MenuRuntime {
            hwnd,
            painter,
            dpi: Cell::new(unsafe { GetDpiForSystem() }.max(96)),
            entries: RefCell::new(Vec::new()),
            layout: RefCell::new(None),
            open: Cell::new(false),
            hovered: Cell::new(None),
            slide: RefCell::new(None),
            timer_running: Cell::new(false),
            mouse_hook: Cell::new(None),
            key_hook: Cell::new(None),
            swallow_mouse_up: Cell::new(false),
            swallow_key_up: Cell::new(None),
        });
        MENUS.with(|menus| {
            menus
                .borrow_mut()
                .insert(hwnd.0 as isize, Rc::downgrade(&runtime));
        });
        Ok(Self {
            runtime,
            _template: template,
        })
    }

    /// 在 `anchor`（屏幕坐标，通常就是鼠标位置）附近弹出菜单；给了 `avoid`（悬浮工具栏内容矩形）
    /// 就优先摆在它上方 / 下方，尽量不盖住工具栏。
    pub(super) fn show(&self, entries: Vec<MenuEntry>, anchor: POINT, avoid: Option<RECT>) {
        Rc::clone(&self.runtime).show(entries, anchor, avoid);
    }

    /// 收起菜单（没显示过也无妨）。
    pub(super) fn hide(&self) {
        self.runtime.hide();
    }

    /// 菜单当前是否展开着：悬浮工具栏据此暂时屏蔽图标悬停提示。
    pub(super) fn is_open(&self) -> bool {
        self.runtime.open.get()
    }
}

impl Drop for PopupMenu {
    fn drop(&mut self) {
        self.runtime.shutdown();
        MENUS.with(|menus| {
            menus.borrow_mut().remove(&(self.runtime.hwnd.0 as isize));
        });
    }
}

/// 菜单的几何（逻辑点 + 首次定位后的屏幕像素原点）。
#[derive(Clone)]
struct MenuLayout {
    /// 内容区宽高（点）。
    width: f32,
    height: f32,
    /// 单行高（点）。
    row_height: f32,
    /// 菜单项文字左边距（点），`Row` 的 `text_x`。
    text_x: f32,
    /// 左侧打勾图标列的起点与图标尺寸（点）。
    icon_x: f32,
    icon_size: f32,
    /// 这个菜单是否预留了左侧图标列。
    has_icon: bool,
    /// 候选项字号（点）。
    font_size: f32,
    /// 菜单项数。
    rows: usize,
    /// 渲染用的 DPI。
    dpi: u32,
    /// 点 → 像素倍数。
    scale: f32,
    /// 阴影留白（物理像素）。
    margin: i32,
    /// 内容区左上角的屏幕坐标（物理像素）。
    left: i32,
    top: i32,
}

impl MenuLayout {
    /// 第 `index` 项的高亮矩形（内容区坐标，点）。
    fn row_rect(&self, index: usize) -> HighlightRect {
        let top = PADDING + self.row_height * index as f32;
        HighlightRect::new(
            PADDING / 2.0,
            top,
            self.width - PADDING / 2.0,
            top + self.row_height,
        )
    }

    /// 第 `index` 项文字左上角（内容区坐标，点）。
    fn text_pos(&self, index: usize) -> (f32, f32) {
        (
            self.text_x,
            PADDING + self.row_height * index as f32 + ROW_PADDING,
        )
    }

    /// 内容区点坐标落在第几项上。
    fn item_at_point(&self, x: f32, y: f32) -> Option<usize> {
        if x < 0.0 || x >= self.width || y < PADDING {
            return None;
        }
        let index = ((y - PADDING) / self.row_height).floor() as usize;
        (index < self.rows).then_some(index)
    }
}

/// 正在跑的高亮滑动：起点矩形 + 开始时刻；终点是当前悬停项。
#[derive(Clone, Copy)]
struct Slide {
    from: HighlightRect,
    started: Instant,
}

/// 一次菜单打开期间的运行状态。
struct MenuRuntime {
    hwnd: HWND,
    painter: SharedPainter,
    dpi: Cell<u32>,
    entries: RefCell<Vec<MenuEntry>>,
    layout: RefCell<Option<MenuLayout>>,
    open: Cell<bool>,
    hovered: Cell<Option<usize>>,
    slide: RefCell<Option<Slide>>,
    timer_running: Cell<bool>,
    mouse_hook: Cell<Option<HHOOK>>,
    key_hook: Cell<Option<HHOOK>>,
    /// 外面按下时吞掉配对的抬起。
    swallow_mouse_up: Cell<bool>,
    /// 吞掉的按键：配对的抬起也吞掉。
    swallow_key_up: Cell<Option<u32>>,
}

impl MenuRuntime {
    fn show(self: &Rc<Self>, entries: Vec<MenuEntry>, anchor: POINT, avoid: Option<RECT>) {
        if entries.is_empty() {
            return;
        }
        // 上一次点外面收起的配对抬起还没来也要先强制收干净，别让旧状态带进新菜单。
        self.swallow_mouse_up.set(false);
        self.hide();
        let dpi = monitor::dpi_near(anchor)
            .or_else(|| {
                let dpi = unsafe { GetDpiForWindow(self.hwnd) };
                (dpi != 0).then_some(dpi)
            })
            .unwrap_or(self.dpi.get())
            .max(1);
        self.dpi.set(dpi);
        let Some(layout) = self.layout_for(&entries, dpi) else {
            return;
        };
        *self.entries.borrow_mut() = entries;
        *self.layout.borrow_mut() = Some(layout.clone());
        self.hovered.set(None);
        self.slide.replace(None);
        let Some(rendered) = self.compose(&layout, None, None) else {
            self.hide();
            return;
        };
        let content = (
            rendered.content_width as i32,
            rendered.content_height as i32,
        );
        let gap = ((GAP * dpi as f32) / 96.0).round().max(1.0) as i32;
        let work = monitor::work_area_near(anchor);
        let (left, top) = place_in(anchor, content, work, gap, avoid);
        let mut placed = layout;
        placed.margin = rendered.content_x as i32;
        placed.left = left;
        placed.top = top;
        *self.layout.borrow_mut() = Some(placed);
        if let Err(error) = layered::present(
            self.hwnd,
            &rendered.pixmap,
            (
                left - rendered.content_x as i32,
                top - rendered.content_y as i32,
            ),
            255,
        ) {
            tracing::warn!(%error, "弹出菜单贴图失败");
            self.hide();
            return;
        }
        self.open.set(true);
        ACTIVE.with(|active| *active.borrow_mut() = Some(Rc::clone(self)));
        self.install_hooks();
        let _ = unsafe { ShowWindow(self.hwnd, SW_SHOWNA) };
        // 状态条本身也是置顶窗：显示后再把菜单抬到置顶带最前，免得被状态条盖住。
        let _ = unsafe {
            SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            )
        };
        tracing::info!(
            x = left,
            y = top,
            width = content.0,
            height = content.1,
            items = self.entries.borrow().len(),
            "弹出菜单已弹出"
        );
    }

    fn hide(&self) {
        let was_open = self.open.replace(false);
        // 外面按下那个配对的抬起还等着吞：菜单先藏起来，但鼠标钩子与 ACTIVE 留到抬起被吞掉，
        // 否则右键松开会漏给下面的应用、弹出它自己的右键菜单。
        if self.swallow_mouse_up.get() {
            self.uninstall_key_hook();
        } else {
            self.clear_active();
            self.uninstall_hooks();
        }
        self.stop_timer();
        self.slide.replace(None);
        self.hovered.set(None);
        self.swallow_key_up.set(None);
        self.entries.borrow_mut().clear();
        self.layout.replace(None);
        if was_open {
            let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
            tracing::info!("弹出菜单已收起");
        }
    }

    /// 窗口销毁前强制收尾（清掉可能还挂着的鼠标钩子）。
    fn shutdown(&self) {
        self.swallow_mouse_up.set(false);
        self.hide();
    }

    fn clear_active(&self) {
        ACTIVE.with(|active| {
            let mut active = active.borrow_mut();
            if active
                .as_ref()
                .is_some_and(|current| current.hwnd == self.hwnd)
            {
                *active = None;
            }
        });
    }

    /// 按当前字体 / 菜单项量尺寸（点）；菜单宽度至少 `MIN_WIDTH`，全部菜单项完整显示。
    fn layout_for(&self, entries: &[MenuEntry], dpi: u32) -> Option<MenuLayout> {
        let mut guard = self.painter.borrow_mut();
        let painter = guard.as_mut()?;
        let (_, font_size) = painter.text_font(FontSlot::Candidate);
        let mut max_width = 0.0_f32;
        let mut max_height = 0.0_f32;
        for entry in entries {
            let (width, height) =
                painter.measure_text(&entry.label, FontSlot::Candidate, font_size);
            max_width = max_width.max(width);
            max_height = max_height.max(height);
        }
        let has_icon = entries.iter().any(|entry| entry.reserve_icon);
        let (text_x, icon_x, icon_size) = if has_icon {
            (PADDING + ICON_SIZE + ICON_GAP, PADDING, ICON_SIZE)
        } else {
            (PADDING + TEXT_INSET, 0.0, 0.0)
        };
        let row_height = max_height.max(font_size) + ROW_PADDING * 2.0;
        let width = (text_x + max_width + PADDING).max(MIN_WIDTH);
        let height = PADDING * 2.0 + row_height * entries.len() as f32;
        Some(MenuLayout {
            width,
            height,
            row_height,
            text_x,
            icon_x,
            icon_size,
            has_icon,
            font_size,
            rows: entries.len(),
            dpi,
            scale: dpi as f32 / 96.0,
            margin: 0,
            left: 0,
            top: 0,
        })
    }

    /// 组一帧文档并渲染（带候选窗同源的面板底色、圆角与阴影）。
    fn compose(
        &self,
        layout: &MenuLayout,
        highlight: Option<HighlightRect>,
        hovered: Option<usize>,
    ) -> Option<Rendered> {
        let entries = self.entries.borrow();
        let mut guard = self.painter.borrow_mut();
        let painter = guard.as_mut()?;
        let palette = painter.palette();
        let corner_radius = painter.corner_radius();
        let document = build_document(&entries, layout, highlight, hovered, palette, corner_radius);
        painter
            .render_document(&document, layout.dpi, true, true)
            .map(|rendered| rendered.rendered)
    }

    /// 按当前悬停项与滑动进度重画一帧并原地贴图。
    fn redraw(&self) {
        if !self.open.get() {
            return;
        }
        let Some(layout) = self.layout.borrow().clone() else {
            return;
        };
        let hovered = self.hovered.get();
        let target = hovered.map(|index| layout.row_rect(index));
        let highlight = match (self.slide.borrow().as_ref(), target) {
            (Some(slide), Some(target)) => {
                match eased_progress(slide.started.elapsed(), SLIDE_MS) {
                    Some(progress) => Some(HighlightRect::lerp(slide.from, target, progress)),
                    None => Some(target),
                }
            }
            (_, target) => target,
        };
        let Some(rendered) = self.compose(&layout, highlight, hovered) else {
            return;
        };
        let x = layout.left - rendered.content_x as i32;
        let y = layout.top - rendered.content_y as i32;
        if let Err(error) = layered::present(self.hwnd, &rendered.pixmap, (x, y), 255) {
            tracing::warn!(%error, "弹出菜单重绘失败");
            self.hide();
        }
    }

    /// 鼠标移到第 `next` 项（`None` = 不在任何项上）：换高亮并从当前视觉位置起滑。
    fn set_hovered(&self, next: Option<usize>) {
        if !self.open.get() {
            return;
        }
        let previous = self.hovered.replace(next);
        if previous == next {
            return;
        }
        let Some(layout) = self.layout.borrow().clone() else {
            return;
        };
        if next.is_none() {
            self.slide.replace(None);
            self.stop_timer();
            self.redraw();
            return;
        }
        if let Some(previous) = previous {
            let now = Instant::now();
            let previous_target = layout.row_rect(previous);
            let from = match self.slide.borrow().as_ref() {
                Some(slide) => {
                    match eased_progress(now.saturating_duration_since(slide.started), SLIDE_MS) {
                        Some(progress) => {
                            HighlightRect::lerp(slide.from, previous_target, progress)
                        }
                        None => previous_target,
                    }
                }
                None => previous_target,
            };
            self.slide.replace(Some(Slide { from, started: now }));
            self.start_timer();
        } else {
            // 鼠标刚进入菜单：不做入场动画，直接出现在目标项。
            self.slide.replace(None);
            self.stop_timer();
        }
        self.redraw();
    }

    fn start_timer(&self) {
        if self.timer_running.replace(true) {
            return;
        }
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_ID, FRAME_MS, None);
        }
    }

    fn stop_timer(&self) {
        if self.timer_running.replace(false) {
            let _ = unsafe { KillTimer(Some(self.hwnd), TIMER_ID) };
        }
    }

    /// 滑动定时器到点：没走完就按进度重画，走完就清掉滑动并画最终位置。
    fn on_timer(&self) {
        if !self.open.get() {
            self.stop_timer();
            return;
        }
        let finished = match self.slide.borrow().as_ref() {
            Some(slide) => slide.started.elapsed() >= Duration::from_millis(SLIDE_MS),
            None => {
                self.stop_timer();
                return;
            }
        };
        if finished {
            self.slide.replace(None);
            self.stop_timer();
        }
        self.redraw();
    }

    /// 客户区坐标 → 内容区点坐标。
    fn content_point(&self, client_x: i32, client_y: i32) -> Option<(f32, f32)> {
        let layout = self.layout.borrow();
        let layout = layout.as_ref()?;
        let scale = layout.scale.max(f32::EPSILON);
        Some((
            (client_x - layout.margin) as f32 / scale,
            (client_y - layout.margin) as f32 / scale,
        ))
    }

    /// 客户区坐标是不是落在面板内容区里（阴影留白不算）。
    fn content_hit_client(&self, client_x: i32, client_y: i32) -> bool {
        let Some((x, y)) = self.content_point(client_x, client_y) else {
            return false;
        };
        let layout = self.layout.borrow();
        layout
            .as_ref()
            .is_some_and(|layout| x >= 0.0 && x < layout.width && y >= 0.0 && y < layout.height)
    }

    fn item_at_client(&self, client_x: i32, client_y: i32) -> Option<usize> {
        let (x, y) = self.content_point(client_x, client_y)?;
        let layout = self.layout.borrow();
        layout.as_ref()?.item_at_point(x, y)
    }

    fn update_hover_client(&self, client_x: i32, client_y: i32) {
        self.set_hovered(self.item_at_client(client_x, client_y));
    }

    fn click_client(&self, client_x: i32, client_y: i32) {
        match self.item_at_client(client_x, client_y) {
            Some(index) => self.activate(index),
            None => self.hide(),
        }
    }

    /// 选中第 `index` 项：先收起菜单（摘钩子），再执行动作。
    fn activate(&self, index: usize) {
        let action = self
            .entries
            .borrow()
            .get(index)
            .map(|entry| Rc::clone(&entry.action));
        self.hide();
        if let Some(action) = action {
            action();
        }
    }

    fn track_mouse_leave(&self) {
        let mut track = TRACKMOUSEEVENT {
            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: self.hwnd,
            dwHoverTime: 0,
        };
        let _ = unsafe { TrackMouseEvent(&mut track) };
    }

    fn install_hooks(&self) {
        if self.mouse_hook.get().is_none() {
            match unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook_proc), None, 0) } {
                Ok(hook) => self.mouse_hook.set(Some(hook)),
                Err(error) => {
                    tracing::warn!(%error, "装弹出菜单鼠标钩子失败，点外面可能收不起菜单")
                }
            }
        }
        if self.key_hook.get().is_none() {
            match unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(key_hook_proc), None, 0) } {
                Ok(hook) => self.key_hook.set(Some(hook)),
                Err(error) => tracing::warn!(%error, "装弹出菜单键盘钩子失败，Esc 可能收不起菜单"),
            }
        }
    }

    fn uninstall_hooks(&self) {
        self.uninstall_mouse_hook();
        self.uninstall_key_hook();
    }

    fn uninstall_mouse_hook(&self) {
        if let Some(hook) = self.mouse_hook.take() {
            let _ = unsafe { UnhookWindowsHookEx(hook) };
        }
    }

    fn uninstall_key_hook(&self) {
        if let Some(hook) = self.key_hook.take() {
            let _ = unsafe { UnhookWindowsHookEx(hook) };
        }
    }

    /// 菜单内容区在屏幕上的矩形（物理像素）。
    fn content_screen_rect(&self) -> Option<(i32, i32, i32, i32)> {
        let layout = self.layout.borrow();
        let layout = layout.as_ref()?;
        let width = (layout.width * layout.scale).ceil() as i32;
        let height = (layout.height * layout.scale).ceil() as i32;
        Some((layout.left, layout.top, width, height))
    }

    /// 全局鼠标钩子：菜单外面按下时吞掉并投「收起」消息；抬起配对的也吞掉。
    fn on_global_mouse(&self, message: u32, point: POINT) -> bool {
        if !self.open.get() {
            if self.swallow_mouse_up.get() {
                match message {
                    WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP => {
                        self.swallow_mouse_up.set(false);
                        self.uninstall_mouse_hook();
                        self.clear_active();
                        return true;
                    }
                    WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => return true,
                    _ => {}
                }
            }
            return false;
        }
        let inside = self
            .content_screen_rect()
            .is_some_and(|(left, top, width, height)| {
                point.x >= left
                    && point.x < left + width
                    && point.y >= top
                    && point.y < top + height
            });
        match message {
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
                if inside {
                    if message == WM_LBUTTONDOWN {
                        false
                    } else {
                        self.post_dismiss();
                        true
                    }
                } else {
                    self.swallow_mouse_up.set(true);
                    self.post_dismiss();
                    true
                }
            }
            WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP => self.swallow_mouse_up.replace(false),
            _ => false,
        }
    }

    /// 全局键盘钩子：Esc 收起，上下方向键挪高亮（带滑动），回车选当前项。
    fn on_global_key(&self, vk: u16, key_down: bool, key_up: bool) -> bool {
        if !self.open.get() {
            return false;
        }
        if key_up {
            if self.swallow_key_up.get() == Some(u32::from(vk)) {
                self.swallow_key_up.set(None);
                return true;
            }
            return false;
        }
        if !key_down || modifiers_down() {
            return false;
        }
        let handled = vk == VK_ESCAPE.0 || vk == VK_UP.0 || vk == VK_DOWN.0 || vk == VK_RETURN.0;
        if !handled {
            return false;
        }
        self.swallow_key_up.set(Some(u32::from(vk)));
        if vk == VK_ESCAPE.0 {
            self.post_dismiss();
        } else {
            let _ = unsafe {
                PostMessageW(
                    Some(self.hwnd),
                    WM_MENU_KEY,
                    WPARAM(usize::from(vk)),
                    LPARAM(0),
                )
            };
        }
        true
    }

    fn post_dismiss(&self) {
        let _ = unsafe { PostMessageW(Some(self.hwnd), WM_MENU_DISMISS, WPARAM(0), LPARAM(0)) };
    }

    fn on_key_message(&self, vk: u16) {
        if !self.open.get() {
            return;
        }
        if vk == VK_ESCAPE.0 {
            self.hide();
        } else if vk == VK_UP.0 || vk == VK_DOWN.0 {
            let count = self.entries.borrow().len();
            if count == 0 {
                return;
            }
            let next = match self.hovered.get() {
                Some(index) if vk == VK_DOWN.0 => (index + 1) % count,
                Some(index) => (index + count - 1) % count,
                None if vk == VK_DOWN.0 => 0,
                None => count - 1,
            };
            self.set_hovered(Some(next));
        } else if vk == VK_RETURN.0
            && let Some(index) = self.hovered.get()
        {
            self.activate(index);
        }
    }
}

/// 组装菜单文档：一块自绘面板，draw 里先画高亮条、再画左侧打勾列与各项文字，局部 regions 按项列出。
fn build_document(
    entries: &[MenuEntry],
    layout: &MenuLayout,
    highlight: Option<HighlightRect>,
    hovered: Option<usize>,
    palette: Palette,
    corner_radius: f32,
) -> Document {
    let mut draw = Vec::with_capacity(entries.len() * 2 + usize::from(highlight.is_some()));
    if let Some(rect) = highlight {
        draw.push(Element::Rect {
            x: rect.left,
            y: rect.top,
            width: rect.width(),
            height: rect.height(),
            radius: corner_radius / 2.0,
            color: palette.highlight,
        });
    }
    let mut regions = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        let color = if hovered == Some(index) {
            palette.highlight_text
        } else {
            palette.text
        };
        if layout.has_icon
            && let Some(icon) = entry.icon
        {
            let y = PADDING
                + layout.row_height * index as f32
                + (layout.row_height - layout.icon_size) / 2.0;
            draw.push(Element::Svg {
                x: layout.icon_x,
                y,
                size: layout.icon_size,
                source: icon.to_owned(),
                tint: Some(color),
            });
        }
        let (x, y) = layout.text_pos(index);
        draw.push(Element::Text {
            x,
            y,
            text: entry.label.clone(),
            size: layout.font_size,
            slot: FontSlot::Candidate,
            family: None,
            ligatures: false,
            color,
            italic: false,
        });
        let rect = layout.row_rect(index);
        regions.push(Region::new(
            format!("item_{index}"),
            HitShape::Rect(HitRect::new(
                rect.left,
                rect.top,
                rect.width(),
                rect.height(),
            )),
            false,
        ));
    }
    let panel = SelfDrawingPanel {
        x: 0.0,
        y: 0.0,
        width: layout.width,
        height: layout.height,
        clip: true,
        opacity: 255,
        draw,
        children: Vec::new(),
        regions: regions.clone(),
    };
    Document {
        width: layout.width,
        height: layout.height,
        elements: vec![Element::SelfDrawingPanel(panel)],
        regions,
        control_names: Vec::new(),
        instances: Default::default(),
        scroll_targets: Vec::new(),
        animating: false,
    }
}

/// 菜单相对光标 / 悬浮工具栏的摆放：给了 `avoid`（工具栏内容矩形）就优先摆在它下方，下面放不下
/// 翻到它上方，避免盖住工具栏；没有 `avoid` 时按光标下方 / 上方处理。横向 / 纵向都夹进工作区。
fn place_in(
    anchor: POINT,
    content: (i32, i32),
    work: RECT,
    gap: i32,
    avoid: Option<RECT>,
) -> (i32, i32) {
    let max_x = (work.right - content.0).max(work.left);
    let x = anchor.x.clamp(work.left, max_x);
    let max_y = (work.bottom - content.1).max(work.top);
    let (below, above) = match avoid {
        Some(rect) => (rect.bottom + gap, rect.top - gap - content.1),
        None => (anchor.y + gap, anchor.y - gap - content.1),
    };
    let y = if below + content.1 <= work.bottom {
        below.clamp(work.top, max_y)
    } else if above >= work.top {
        above
    } else {
        max_y
    };
    (x, y)
}

/// cubic ease-out：起步快、收尾慢（与候选窗口高亮滑动同一缓动）。
fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// 已缓动的进度；到 `total_ms` 后返回 `None`。
fn eased_progress(elapsed: Duration, total_ms: u64) -> Option<f32> {
    let total = Duration::from_millis(total_ms);
    if elapsed >= total {
        return None;
    }
    Some(ease_out_cubic(elapsed.as_secs_f32() / total.as_secs_f32()))
}

fn modifiers_down() -> bool {
    [VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN]
        .into_iter()
        .any(|key| unsafe { GetAsyncKeyState(i32::from(key.0)) } < 0)
}

fn active_runtime() -> Option<Rc<MenuRuntime>> {
    ACTIVE.with(|active| active.borrow().clone())
}

unsafe extern "system" fn mouse_hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let event = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
        if let Some(runtime) = active_runtime()
            && runtime.on_global_mouse(wparam.0 as u32, event.pt)
        {
            return LRESULT(1);
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

unsafe extern "system" fn key_hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let event = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let key_down = wparam.0 == WM_KEYDOWN as usize || wparam.0 == WM_SYSKEYDOWN as usize;
        let key_up = wparam.0 == WM_KEYUP as usize || wparam.0 == WM_SYSKEYUP as usize;
        if let Some(runtime) = active_runtime()
            && runtime.on_global_key(event.vkCode as u16, key_down, key_up)
        {
            return LRESULT(1);
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

fn with_menu(hwnd: HWND, act: impl FnOnce(&MenuRuntime)) {
    let runtime = MENUS.with(|menus| {
        menus
            .borrow()
            .get(&(hwnd.0 as isize))
            .and_then(Weak::upgrade)
    });
    if let Some(runtime) = runtime {
        act(&runtime);
    }
}

fn client_x(lparam: LPARAM) -> i32 {
    (lparam.0 & 0xFFFF) as i16 as i32
}

fn client_y(lparam: LPARAM) -> i32 {
    ((lparam.0 >> 16) & 0xFFFF) as i16 as i32
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_NCHITTEST => {
            // WM_NCHITTEST 的 lparam 是屏幕坐标；先换成客户区坐标再判内容区。
            let mut point = POINT {
                x: client_x(lparam),
                y: client_y(lparam),
            };
            let mut hit = false;
            if unsafe { ScreenToClient(hwnd, &mut point) }.as_bool() {
                with_menu(hwnd, |runtime| {
                    hit = runtime.content_hit_client(point.x, point.y);
                });
            }
            LRESULT(if hit {
                HTCLIENT as isize
            } else {
                HTTRANSPARENT as isize
            })
        }
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_MOUSEMOVE => {
            let x = client_x(lparam);
            let y = client_y(lparam);
            with_menu(hwnd, |runtime| {
                runtime.track_mouse_leave();
                runtime.update_hover_client(x, y);
            });
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            with_menu(hwnd, |runtime| runtime.set_hovered(None));
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = client_x(lparam);
            let y = client_y(lparam);
            with_menu(hwnd, |runtime| runtime.click_client(x, y));
            LRESULT(0)
        }
        WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
            with_menu(hwnd, MenuRuntime::hide);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_ID => {
            with_menu(hwnd, MenuRuntime::on_timer);
            LRESULT(0)
        }
        WM_MENU_DISMISS => {
            with_menu(hwnd, MenuRuntime::hide);
            LRESULT(0)
        }
        WM_MENU_KEY => {
            with_menu(hwnd, |runtime| runtime.on_key_message(wparam.0 as u16));
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn work() -> RECT {
        RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        }
    }

    fn layout(rows: usize, row_height: f32) -> MenuLayout {
        MenuLayout {
            width: 200.0,
            height: PADDING * 2.0 + row_height * rows as f32,
            row_height,
            text_x: PADDING + TEXT_INSET,
            icon_x: 0.0,
            icon_size: 0.0,
            has_icon: false,
            font_size: 16.0,
            rows,
            dpi: 96,
            scale: 1.0,
            margin: 8,
            left: 100,
            top: 100,
        }
    }

    /// 勾选菜单：只有选中项画打勾 SVG，三项文字左边距相同（未选中项也留出图标列）。
    #[test]
    fn checked_entries_draw_one_tick_and_align_all_labels() {
        let entries = vec![
            MenuEntry::checked("全键拼音", || {}, false),
            MenuEntry::checked("双键拼音", || {}, true),
            MenuEntry::checked("形码输入", || {}, false),
        ];
        let layout = MenuLayout {
            width: 200.0,
            height: PADDING * 2.0 + 27.0 * 3.0,
            row_height: 27.0,
            text_x: PADDING + ICON_SIZE + ICON_GAP,
            icon_x: PADDING,
            icon_size: ICON_SIZE,
            has_icon: true,
            font_size: 16.0,
            rows: 3,
            dpi: 96,
            scale: 1.0,
            margin: 8,
            left: 100,
            top: 100,
        };
        let document = build_document(&entries, &layout, None, None, Palette::new(), 8.0);
        let Element::SelfDrawingPanel(panel) = &document.elements[0] else {
            panic!("菜单应是一块自绘面板");
        };
        let icons: Vec<&Element> = panel
            .draw
            .iter()
            .filter(|element| matches!(element, Element::Svg { .. }))
            .collect();
        assert_eq!(icons.len(), 1, "只有当前选中的一项画打勾");
        let Element::Svg { source, .. } = icons[0] else {
            unreachable!()
        };
        assert_eq!(source, CHECK_SVG);
        let text_x: Vec<f32> = panel
            .draw
            .iter()
            .filter_map(|element| match element {
                Element::Text { x, .. } => Some(*x),
                _ => None,
            })
            .collect();
        assert_eq!(text_x, vec![layout.text_x; 3], "三项文字左对齐");
    }

    /// 高亮矩形与文字位置照竖排候选窗口：高亮横向拉满、行高含上下留白。
    #[test]
    fn row_rects_match_the_vertical_candidate_layout() {
        let layout = layout(3, 27.0);
        let first = layout.row_rect(0);
        assert_eq!(
            first,
            HighlightRect::new(4.0, 8.0, 196.0, 35.0),
            "高亮条从内边距一半拉到另一边内边距一半"
        );
        let second = layout.row_rect(1);
        assert_eq!(second.top, 35.0);
        assert_eq!(second.bottom, 62.0);
        assert_eq!(layout.height, 8.0 * 2.0 + 27.0 * 3.0);
    }

    #[test]
    fn points_in_rows_hit_the_right_item_and_padding_does_not() {
        let layout = layout(3, 27.0);
        assert_eq!(layout.item_at_point(20.0, 8.0), Some(0));
        assert_eq!(layout.item_at_point(20.0, 34.9), Some(0));
        assert_eq!(layout.item_at_point(20.0, 35.0), Some(1));
        assert_eq!(layout.item_at_point(20.0, 62.0), Some(2));
        assert_eq!(layout.item_at_point(20.0, 90.0), None, "底部内边距不算项");
        assert_eq!(layout.item_at_point(20.0, 4.0), None, "顶部内边距不算项");
        assert_eq!(layout.item_at_point(200.0, 20.0), None);
    }

    /// 菜单默认在光标下方；下面放不下翻到上方；右边放不下往左夹。
    #[test]
    fn placement_prefers_below_then_flips_above_and_clamps() {
        assert_eq!(
            place_in(POINT { x: 100, y: 100 }, (200, 120), work(), 2, None),
            (100, 102)
        );
        assert_eq!(
            place_in(POINT { x: 1900, y: 100 }, (200, 120), work(), 2, None),
            (1720, 102),
            "右边超出工作区时向左夹"
        );
        assert_eq!(
            place_in(POINT { x: 100, y: 1000 }, (200, 120), work(), 2, None),
            (100, 878),
            "下面放不下时翻到光标上方"
        );
        assert_eq!(
            place_in(POINT { x: -50, y: 100 }, (400, 100), work(), 2, None),
            (0, 102)
        );
    }

    /// 给了悬浮工具栏内容矩形：下面放不下就摆在工具栏上方，不盖住工具栏。
    #[test]
    fn placement_avoids_covering_the_toolbar() {
        let toolbar = RECT {
            left: 1720,
            top: 1000,
            right: 1920,
            bottom: 1040,
        };
        let placed = place_in(
            POINT { x: 1840, y: 1020 },
            (160, 97),
            work(),
            2,
            Some(toolbar),
        );
        assert_eq!(placed, (1760, 901), "工具栏在底部时菜单贴在它上方");
        assert!(placed.1 + 97 <= toolbar.top, "菜单底边不压到工具栏");
    }

    /// 高亮滑动与候选窗口同一套缓动：中点已过半（ease-out），到时长后返回 None。
    #[test]
    fn slide_eases_out_and_stops_at_the_duration() {
        assert_eq!(eased_progress(Duration::ZERO, SLIDE_MS), Some(0.0));
        let middle = eased_progress(Duration::from_millis(SLIDE_MS / 2), SLIDE_MS).unwrap();
        assert!(middle > 0.5, "ease-out 中点应过半：{middle}");
        assert_eq!(
            eased_progress(Duration::from_millis(SLIDE_MS), SLIDE_MS),
            None
        );
        assert_eq!(
            HighlightRect::lerp(
                HighlightRect::new(4.0, 8.0, 196.0, 35.0),
                HighlightRect::new(4.0, 35.0, 196.0, 62.0),
                0.5
            ),
            HighlightRect::new(4.0, 21.5, 196.0, 48.5)
        );
    }
}
