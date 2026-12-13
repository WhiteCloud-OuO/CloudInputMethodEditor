//! 进程内候选窗：在 TSF DLL 进程里用 GDI 自绘一扇分层窗口，owner 设成宿主窗口。
//!
//! 为什么需要它：开始菜单 / 任务栏搜索这类系统界面宿主的 z-band 比普通顶层窗高，Server 进程的
//! uiAccess 分层窗会被盖住；候选窗建在宿主进程里、owner 是宿主窗口，就跟着宿主一起合成。
//! 另外，`[candidate] in_process_programs` 名单里的程序（无边框全屏游戏等）也走这条。
//!
//! **这一层只管「画」：特殊候选窗口不参与鼠标交互**——`WM_NCHITTEST` 一律回 `HTTRANSPARENT`，
//! 点击与滚轮全部穿透给下面的宿主窗口；选词与上屏只走键盘（宿主 UIElement 的 `Select` / `Finalize`）。

pub(crate) mod canvas;
pub(crate) mod host;
mod paint;

use std::cell::{Cell, RefCell};
use std::time::Instant;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT as WINRECT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetDC, ReleaseDC};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, HTTRANSPARENT, IDC_ARROW, KillTimer,
    LoadCursorW, MA_NOACTIVATE, SW_HIDE, SW_SHOWNA, SetTimer, ShowWindow, WM_MOUSEACTIVATE,
    WM_NCHITTEST, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_POPUP,
};
use windows::core::{PCWSTR, Result, w};

use cloudime_platform::protocol::{CandidateStyle, Frame, ScreenRect};

use self::paint::{Layout, Resources};
use crate::com::log::log;
use crate::com::window_class::WindowClass;
use crate::com::{dll_instance, service};

const CLASS_NAME: PCWSTR = w!("CloudIMETsfCandidateWindow");
static CLASS: WindowClass = WindowClass::new();

/// 光标行与候选窗之间的间隙（逻辑像素）。
const CARET_GAP: i32 = 2;

/// 高亮条滑动动画：总时长与定时器间隔。
const HIGHLIGHT_ANIM_MS: f32 = 120.0;
const ANIM_TIMER_ID: usize = 1;
const ANIM_FRAME_MS: u32 = 16;

/// 进程内候选窗口（每个 TSF 线程一扇）。
pub(crate) struct CandidateWindow {
    hwnd: HWND,

    /// 建窗时绑的宿主窗口：换宿主就重建，owner 决定继承哪个 z-band。
    host: HWND,

    /// GDI 字体；DPI 或样式变了重建。
    resources: RefCell<Option<Resources>>,

    /// Server 下发的画法设置。
    style: RefCell<CandidateStyle>,

    /// 窗口此刻可见。
    visible: Cell<bool>,

    /// 最近一次画的那一帧与布局：高亮动画每 16ms 重画时要用。
    frame: RefCell<Frame>,
    layout: RefCell<Option<Layout>>,
    anchor: Cell<Option<ScreenRect>>,
    size: Cell<(i32, i32)>,
    pos: Cell<(i32, i32)>,

    /// 当前高亮条位置（画布坐标）；高亮切换时从这里滑到新位置。
    highlight: Cell<Option<WINRECT>>,
    animation: RefCell<Option<HighlightAnimation>>,

    /// 这一帧是不是竖排反向排列（窗口在光标上方 + 自动反向）。
    reversed: Cell<bool>,
}

/// 一次高亮滑动：起点 / 终点矩形与开始时间。
#[derive(Clone, Copy)]
struct HighlightAnimation {
    from: WINRECT,
    to: WINRECT,
    start: Instant,
}

impl CandidateWindow {
    /// 建一扇隐藏的候选窗，owner 是宿主窗口（继承宿主 z-band）。
    pub(crate) fn new(host: HWND, style: CandidateStyle) -> Result<Self> {
        CLASS.ensure(|| WNDCLASSEXW {
            lpfnWndProc: Some(wndproc),
            hInstance: dll_instance(),
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
            lpszClassName: CLASS_NAME,
            ..Default::default()
        })?;
        // 不置顶、不激活：owner 是宿主窗口，z-band 跟着宿主走；`WS_EX_TOOLWINDOW` 不进 Alt+Tab。
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                CLASS_NAME,
                w!("云朵输入法候选"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                Some(host),
                None,
                Some(dll_instance()),
                None,
            )?
        };
        Ok(Self {
            hwnd,
            host,
            resources: RefCell::new(None),
            style: RefCell::new(style),
            visible: Cell::new(false),
            frame: RefCell::new(Frame::default()),
            layout: RefCell::new(None),
            anchor: Cell::new(None),
            size: Cell::new((0, 0)),
            pos: Cell::new((0, 0)),
            highlight: Cell::new(None),
            animation: RefCell::new(None),
            reversed: Cell::new(false),
        })
    }

    pub(crate) fn host(&self) -> HWND {
        self.host
    }

    /// 这一帧是不是竖排反向排列。
    pub(crate) fn reversed(&self) -> bool {
        self.reversed.get()
    }

    pub(crate) fn set_style(&self, style: CandidateStyle) {
        if *self.style.borrow() == style {
            return;
        }
        *self.style.borrow_mut() = style;
        // 下次显示按新字号 / 配色重建字体。
        *self.resources.borrow_mut() = None;
    }

    /// 按光标矩形摆位并显示这一帧；空帧收起。
    pub(crate) fn show(&self, frame: &Frame, anchor: ScreenRect) {
        if frame.is_empty() {
            self.hide();
            return;
        }
        let style = self.style.borrow().clone();
        let dpi = host::dpi_near(POINT {
            x: anchor.left,
            y: anchor.top,
        })
        .or_else(|| {
            let dpi = unsafe { GetDpiForWindow(self.hwnd) };
            (dpi >= 96).then_some(dpi)
        })
        .unwrap_or(96);
        {
            let mut resources = self.resources.borrow_mut();
            if resources
                .as_ref()
                .is_none_or(|current| !current.matches(&style, dpi))
            {
                *resources = Some(Resources::new(&style, dpi));
            }
        }
        let resources_guard = self.resources.borrow();
        let Some(resources) = resources_guard.as_ref() else {
            self.hide();
            return;
        };
        let screen = unsafe { GetDC(None) };
        if screen.is_invalid() {
            self.hide();
            return;
        }
        let mut layout = resources.layout(screen, frame, false);
        let ((x, y), placement) = place(anchor, (layout.width, layout.height));
        let reverse = style.reverse_above
            && placement == Placement::Above
            && frame.layout == cloudime_platform::LayoutMode::Vertical
            && frame.columns == 0;
        if reverse {
            layout = resources.layout(screen, frame, true);
        }
        self.reversed.set(reverse);
        unsafe {
            let _ = ReleaseDC(None, screen);
        }
        if layout.width <= 0 || layout.height <= 0 {
            self.hide();
            return;
        }
        let highlight = resources.highlight_rect(&layout, frame);
        let previous = self.highlight.get();
        let old_frame = self.frame.borrow().clone();
        let same_shape = self.size.get() == (layout.width, layout.height)
            && self
                .layout
                .borrow()
                .as_ref()
                .is_some_and(|old| old.cell_count() == layout.cell_count());
        let animate = self.visible.get()
            && same_shape
            && old_frame.page == frame.page
            && old_frame.highlight != frame.highlight;
        let draw_highlight = if animate && let (Some(from), Some(to)) = (previous, highlight) {
            *self.animation.borrow_mut() = Some(HighlightAnimation {
                from,
                to,
                start: Instant::now(),
            });
            unsafe {
                SetTimer(Some(self.hwnd), ANIM_TIMER_ID, ANIM_FRAME_MS, None);
            }
            Some(from)
        } else {
            *self.animation.borrow_mut() = None;
            unsafe {
                let _ = KillTimer(Some(self.hwnd), ANIM_TIMER_ID);
            }
            highlight
        };
        drop(resources_guard);
        if !self.render(&layout, frame, draw_highlight, (x, y)) {
            self.hide();
            return;
        }
        *self.frame.borrow_mut() = frame.clone();
        self.size.set((layout.width, layout.height));
        *self.layout.borrow_mut() = Some(layout);
        self.anchor.set(Some(anchor));
        self.pos.set((x, y));
        self.highlight.set(highlight);
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNA);
        }
        self.visible.set(true);
    }

    /// 高亮滑动动画的一拍：按已过时间把条子插值到新位置并重画。
    pub(crate) fn animate_step(&self) {
        let Some(animation) = *self.animation.borrow() else {
            return;
        };
        let elapsed = animation.start.elapsed().as_secs_f32() * 1000.0;
        let progress = (elapsed / HIGHLIGHT_ANIM_MS).clamp(0.0, 1.0);
        let rect = lerp_rect(animation.from, animation.to, progress);
        let layout = self.layout.borrow().clone();
        let Some(layout) = layout else {
            return;
        };
        let frame = self.frame.borrow().clone();
        let _ = self.render(&layout, &frame, Some(rect), self.pos.get());
        if progress >= 1.0 {
            *self.animation.borrow_mut() = None;
            unsafe {
                let _ = KillTimer(Some(self.hwnd), ANIM_TIMER_ID);
            }
        }
    }

    /// 画一帧并贴到窗口上；成功返回 `true`。
    fn render(
        &self,
        layout: &Layout,
        frame: &Frame,
        highlight: Option<WINRECT>,
        pos: (i32, i32),
    ) -> bool {
        let style = self.style.borrow().clone();
        let resources = self.resources.borrow();
        let Some(resources) = resources.as_ref() else {
            return false;
        };
        let mut canvas = match canvas::Canvas::new(layout.width, layout.height) {
            Ok(canvas) => canvas,
            Err(error) => {
                log(&format!("进程内候选窗建画布失败: {error}"));
                return false;
            }
        };
        canvas.fill_background(
            paint::rgb(style.background),
            paint::rgb(paint::over(style.border, style.background)),
            resources.radius(),
        );
        resources.paint(&mut canvas, layout, frame, &style, highlight);
        canvas.finish(resources.radius());
        if let Err(error) = canvas::present(self.hwnd, &canvas, pos) {
            log(&format!("进程内候选窗贴图失败: {error}"));
            return false;
        }
        true
    }

    /// 不是按键带来的帧变化（脚本异步回来的在线翻译、提示等）：按上次的锚点重画一次。
    ///
    /// 轮询每 80ms 都会带着最新帧来问一次，帧没变就直接返回，免得白重绘；返回是否真的重画了。
    pub(crate) fn refresh(&self, frame: &Frame) -> bool {
        if !self.visible.get() || !needs_refresh(&self.frame.borrow(), frame) {
            return false;
        }
        let Some(anchor) = self.anchor.get() else {
            return false;
        };
        self.show(frame, anchor);
        // 贴图失败时 `show` 会把窗口收起来：这时别对外说「已经画好了」。
        self.visible.get()
    }

    /// 收起窗口（组句结束 / 换回普通宿主 / 贴图失败）。
    pub(crate) fn hide(&self) {
        if !self.visible.get() {
            return;
        }
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
            let _ = KillTimer(Some(self.hwnd), ANIM_TIMER_ID);
        }
        *self.animation.borrow_mut() = None;
        self.visible.set(false);
    }
}

impl Drop for CandidateWindow {
    fn drop(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), ANIM_TIMER_ID);
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

/// 候选窗相对光标的位置。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Placement {
    /// 光标下方。
    Below,
    /// 光标上方（竖排自动反向只认这一种）。
    Above,
    /// 上下都放不下，摆在光标左右侧。
    Side,
}

/// 候选窗摆在哪：贴光标下方，放不下放上方，两边都放不下再摆到光标左右侧。
fn place(anchor: ScreenRect, content: (i32, i32)) -> ((i32, i32), Placement) {
    place_in(
        anchor,
        content,
        host::work_area_near(POINT {
            x: anchor.left,
            y: anchor.top,
        }),
    )
}

/// [`place`] 的纯计算版本，工作区由调用方给（测试用）。
fn place_in(anchor: ScreenRect, content: (i32, i32), work: WINRECT) -> ((i32, i32), Placement) {
    let clamp_x = |x: i32| x.clamp(work.left, (work.right - content.0).max(work.left));
    let clamp_y = |y: i32| y.clamp(work.top, (work.bottom - content.1).max(work.top));
    let below = anchor.bottom + CARET_GAP;
    let above = anchor.top - CARET_GAP - content.1;
    let below_room = work.bottom - below;
    let above_room = anchor.top - CARET_GAP - work.top;
    // 下方优先；下方不够再看上方。
    if content.1 <= below_room {
        return ((clamp_x(anchor.left), below), Placement::Below);
    }
    if content.1 <= above_room {
        return ((clamp_x(anchor.left), above), Placement::Above);
    }
    // 上下都放不下：先看能不能摆在光标左右侧 —— 宁可盖住旁边，也别盖住正在输入的那一行。
    let right = anchor.right + CARET_GAP;
    let left = anchor.left - CARET_GAP - content.0;
    let centered_y = clamp_y((anchor.top + anchor.bottom - content.1) / 2);
    if right >= work.left && right + content.0 <= work.right {
        return ((right, centered_y), Placement::Side);
    }
    if left >= work.left && left + content.0 <= work.right {
        return ((left, centered_y), Placement::Side);
    }
    // 左右也放不下（窗口比屏幕还大）：选垂直空间更大的一侧贴着光标放，另一头允许出屏。
    let y = if above_room >= below_room {
        above
    } else {
        below
    };
    ((clamp_x(anchor.left), y), Placement::Above)
}

/// 轮询补画用：新帧和窗口上那一帧不一样才值得重画（空帧由调用方收起窗口）。
fn needs_refresh(current: &Frame, next: &Frame) -> bool {
    !next.is_empty() && current != next
}

/// 高亮滑动：两个矩形之间按进度插值。
fn lerp_rect(from: WINRECT, to: WINRECT, progress: f32) -> WINRECT {
    let lerp = |a: i32, b: i32| (a as f32 + (b - a) as f32 * progress).round() as i32;
    WINRECT {
        left: lerp(from.left, to.left),
        top: lerp(from.top, to.top),
        right: lerp(from.right, to.right),
        bottom: lerp(from.bottom, to.bottom),
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        // 特殊候选窗口不参与鼠标交互：点击 / 滚轮全都穿透给下面的宿主窗口。
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        // 高亮滑动动画的一拍。
        WM_TIMER if wparam.0 == ANIM_TIMER_ID => {
            service::with_active(|service| service.animate_in_process_candidates());
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::Foundation::{HWND, RECT};

    use super::{Placement, needs_refresh, place_in};
    use crate::com::candidate_window::host::{classify_name, immersive_host};
    use cloudime_platform::protocol::ScreenRect;

    fn screen(left: i32, top: i32, right: i32, bottom: i32) -> ScreenRect {
        ScreenRect {
            left,
            top,
            right,
            bottom,
        }
    }

    fn work(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn shell_hosts_are_immersive_and_others_are_not() {
        assert!(classify_name("searchhost.exe"));
        assert!(!classify_name("notepad.exe"));
        assert!(!immersive_host(HWND::default()));
    }

    /// 脚本异步回来的译文只改了 `online`：轮询补画必须认得出这是新帧（否则特殊窗口看不到结果）。
    #[test]
    fn a_frame_that_only_changed_its_online_line_still_needs_a_redraw() {
        use cloudime_core::CandidateList;
        use cloudime_platform::protocol::{
            Frame, OnlineLine, OnlineState, PreeditKind, PreeditSegment,
        };

        let current = Frame {
            preedit: vec![PreeditSegment {
                text: "ni".to_owned(),
                kind: PreeditKind::Typed,
            }],
            candidates: CandidateList { items: Vec::new() },
            ..Frame::default()
        };
        let mut next = current.clone();
        assert!(!needs_refresh(&current, &next), "同一帧不用重画");
        next.online = Some(OnlineLine {
            text: "hello".to_owned(),
            state: OnlineState::Done,
        });
        assert!(
            needs_refresh(&current, &next),
            "只多了在线翻译那一行也要重画"
        );
        assert!(!needs_refresh(&next, &Frame::default()), "空帧由调用方收窗");
    }

    #[test]
    fn window_is_placed_below_the_caret_when_it_fits() {
        let ((x, y), placement) = place_in(
            screen(100, 100, 140, 120),
            (200, 150),
            work(0, 0, 1920, 1080),
        );
        assert_eq!((x, y), (100, 122));
        assert_eq!(placement, Placement::Below);
    }

    #[test]
    fn window_flips_above_when_there_is_no_room_below() {
        let ((x, y), placement) = place_in(
            screen(100, 900, 140, 1000),
            (200, 150),
            work(0, 0, 1920, 1040),
        );
        assert_eq!(x, 100);
        assert_eq!(y, 900 - 2 - 150);
        assert_eq!(placement, Placement::Above);
    }

    #[test]
    fn window_is_clamped_into_the_work_area() {
        let ((x, _), _) = place_in(
            screen(1900, 100, 1920, 120),
            (200, 150),
            work(0, 0, 1920, 1080),
        );
        assert_eq!(x, 1720);
    }

    /// 上下都放不下时贴到光标右侧（与常规候选窗口一致），而不是硬压在正在输入的那一行上。
    #[test]
    fn window_goes_beside_the_caret_when_neither_side_fits() {
        let ((x, y), placement) = place_in(
            screen(100, 100, 140, 120),
            (200, 200),
            work(0, 0, 1920, 220),
        );
        assert_eq!(placement, Placement::Side);
        assert_eq!(x, 142);
        assert_eq!(y, (100 + 120 - 200) / 2);
    }

    /// 光标右边也放不下就贴左侧。
    #[test]
    fn window_goes_to_the_left_of_the_caret_when_the_right_side_is_tight() {
        let ((x, _), placement) = place_in(
            screen(1800, 40, 1840, 60),
            (200, 200),
            work(0, 0, 1920, 220),
        );
        assert_eq!(placement, Placement::Side);
        assert_eq!(x, 1800 - 2 - 200);
    }
}
