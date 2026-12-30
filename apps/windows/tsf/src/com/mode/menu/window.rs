//! 托盘菜单窗口：不抢焦点的置顶分层弹出窗 + 嵌套消息循环（同步返回选中项）。
//!
//! 鼠标在窗口内走普通窗口消息；窗口外点击 / Esc / 上下方向键 / 回车靠菜单期间临时安装的
//! `WH_MOUSE_LL` / `WH_KEYBOARD_LL` 钩子处理。钩子只吞键并投消息，绘制与状态变更都在窗口过程里做。

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_CONTROL, VK_DOWN, VK_ESCAPE,
    VK_LWIN, VK_MENU, VK_RETURN, VK_RWIN, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    HHOOK, HTCLIENT, HTTRANSPARENT, HWND_TOPMOST, IDC_ARROW, KBDLLHOOKSTRUCT, KillTimer,
    LoadCursorW, MA_NOACTIVATE, MSG, MSLLHOOKSTRUCT, PostMessageW, SW_HIDE, SW_SHOWNA,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetTimer, SetWindowPos, SetWindowsHookExW, ShowWindow,
    TranslateMessage, UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_APP, WM_KEYDOWN,
    WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEACTIVATE,
    WM_MOUSEMOVE, WM_NCHITTEST, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_TIMER,
    WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use cloudime_platform::protocol::CandidateStyle;

use super::paint::{self, MenuLayout, MenuResources};
use super::{Action, ITEMS};
use crate::com::candidate_window::host;
use crate::com::dll_instance;
use crate::com::log::log;
use crate::com::window_class::WindowClass;

const CLASS_NAME: PCWSTR = w!("CloudIMETrayMenu");
static CLASS: WindowClass = WindowClass::new();

/// 高亮滑动与定时器：与 Server 工具弹出菜单 / 候选窗口鼠标选词同节奏。
const SLIDE_MS: u64 = 150;
const FRAME_MS: u32 = 16;
const TIMER_ID: usize = 1;

/// 菜单与点击位置之间的间隙（逻辑像素）。
const GAP: f32 = 2.0;

/// 钩子投给菜单窗口的私有消息。
const WM_MENU_DISMISS: u32 = WM_APP + 10;
const WM_MENU_KEY: u32 = WM_APP + 11;
const WM_MENU_FINISH: u32 = WM_APP + 12;

thread_local! {
    /// 当前线程打开着的托盘菜单（钩子 / 窗口过程按它找状态）。
    static ACTIVE: RefCell<Option<Rc<MenuState>>> = const { RefCell::new(None) };
}

/// 这次菜单的结局。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Chosen(Action),
    Dismissed,
}

/// 正在跑的高亮滑动：起点矩形 + 开始时刻；终点是当前悬停行。
#[derive(Clone, Copy)]
struct Slide {
    from: RECT,
    started: Instant,
}

struct MenuState {
    hwnd: HWND,
    resources: MenuResources,
    layout: MenuLayout,
    content_pos: Cell<(i32, i32)>,
    hovered: Cell<Option<usize>>,
    slide: RefCell<Option<Slide>>,
    timer_running: Cell<bool>,
    outcome: Cell<Option<Outcome>>,
    /// 外面按下了、等配对抬起被吞掉（菜单已藏，嵌套循环还在等这一拍）。
    pending_mouse_up: Cell<bool>,
    /// 上一次看到的鼠标客户区坐标：键盘选中的高亮在鼠标没真的动之前不被回弹。
    last_mouse: Cell<Option<(i32, i32)>>,
    swallow_key_up: Cell<Option<u32>>,
    mouse_hook: Cell<Option<HHOOK>>,
    key_hook: Cell<Option<HHOOK>>,
}

/// 弹出菜单并阻塞到选定 / 收起；返回选中的动作（取消 / 点外部 / Esc 返回 `None`）。
pub(super) fn run(owner: HWND, point: POINT, style: &CandidateStyle) -> Option<Action> {
    CLASS
        .ensure(|| WNDCLASSEXW {
            lpfnWndProc: Some(wndproc),
            hInstance: dll_instance(),
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
            lpszClassName: CLASS_NAME,
            ..Default::default()
        })
        .ok()?;
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            CLASS_NAME,
            w!("云朵输入法菜单"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            Some(owner),
            None,
            Some(dll_instance()),
            None,
        )
    }
    .ok()?;
    let dpi = host::dpi_near(point)
        .or_else(|| {
            let dpi = unsafe { GetDpiForWindow(hwnd) };
            (dpi >= 96).then_some(dpi)
        })
        .unwrap_or(96);
    let resources = MenuResources::new(style, dpi);
    let widths: Vec<i32> = ITEMS
        .iter()
        .map(|item| resources.text_width(item.label))
        .collect();
    let layout = MenuLayout::new(&resources, &widths);
    let gap = ((GAP * layout.scale) / 96.0).round().max(1.0) as i32;
    let work = host::work_area_near(point);
    let content_pos = place_in(
        point,
        (layout.content_width, layout.content_height),
        work,
        gap,
    );
    let state = Rc::new(MenuState {
        hwnd,
        resources,
        layout,
        content_pos: Cell::new(content_pos),
        hovered: Cell::new(None),
        slide: RefCell::new(None),
        timer_running: Cell::new(false),
        outcome: Cell::new(None),
        pending_mouse_up: Cell::new(false),
        last_mouse: Cell::new(None),
        swallow_key_up: Cell::new(None),
        mouse_hook: Cell::new(None),
        key_hook: Cell::new(None),
    });
    ACTIVE.with(|active| *active.borrow_mut() = Some(Rc::clone(&state)));
    state.install_hooks();
    state.redraw();
    let _ = unsafe { ShowWindow(hwnd, SW_SHOWNA) };
    let _ = unsafe {
        SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
    };
    let mut msg = MSG::default();
    while state.outcome.get().is_none() {
        let got = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if got.0 <= 0 {
            break;
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    let outcome = state.outcome.get().unwrap_or(Outcome::Dismissed);
    ACTIVE.with(|active| *active.borrow_mut() = None);
    state.uninstall_hooks();
    state.stop_timer();
    let _ = unsafe { DestroyWindow(hwnd) };
    match outcome {
        Outcome::Chosen(action) => Some(action),
        Outcome::Dismissed => None,
    }
}

impl MenuState {
    fn finish(&self, outcome: Outcome) {
        if self.outcome.replace(Some(outcome)).is_none() {
            self.post(WM_MENU_FINISH);
        }
    }

    fn post(&self, message: u32) {
        let _ = unsafe { PostMessageW(Some(self.hwnd), message, WPARAM(0), LPARAM(0)) };
    }

    fn redraw(&self) {
        let hovered = self.hovered.get();
        let target = hovered.map(|row| self.layout.row_rect(row));
        let highlight = match (self.slide.borrow().as_ref(), target) {
            (Some(slide), Some(target)) => {
                match eased_progress(slide.started.elapsed(), SLIDE_MS) {
                    Some(progress) => Some(lerp_rect(slide.from, target, progress)),
                    None => Some(target),
                }
            }
            (_, target) => target,
        };
        if let Err(error) = paint::paint(
            self.hwnd,
            self.content_pos.get(),
            &self.resources,
            &self.layout,
            hovered,
            highlight,
        ) {
            log(&format!("托盘菜单贴图失败：{error}"));
            self.finish(Outcome::Dismissed);
        }
    }

    /// 鼠标移到第 `next` 行（`None` = 不在可选项上）：换高亮并从当前视觉位置起滑。
    fn set_hovered(&self, next: Option<usize>) {
        let previous = self.hovered.replace(next);
        if previous == next {
            return;
        }
        if next.is_none() {
            self.slide.replace(None);
            self.stop_timer();
            self.redraw();
            return;
        }
        if let Some(previous) = previous {
            let now = Instant::now();
            let previous_target = self.layout.row_rect(previous);
            let from = match self.slide.borrow().as_ref() {
                Some(slide) => {
                    match eased_progress(now.saturating_duration_since(slide.started), SLIDE_MS) {
                        Some(progress) => lerp_rect(slide.from, previous_target, progress),
                        None => previous_target,
                    }
                }
                None => previous_target,
            };
            self.slide.replace(Some(Slide { from, started: now }));
            self.start_timer();
        } else {
            // 鼠标刚进入菜单：不做入场动画，直接出现在目标行。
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

    fn on_timer(&self) {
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

    /// 客户区坐标 → 行号；不可选的标题返回 `None`，但会先判是否在内容区。
    fn hover_row_at_client(&self, client_x: i32, client_y: i32) -> Option<usize> {
        let x = client_x - self.layout.margin;
        let y = client_y - self.layout.margin;
        self.layout
            .row_at(x, y)
            .filter(|&row| ITEMS[row].action.is_some())
    }

    fn update_hover_client(&self, client_x: i32, client_y: i32) {
        self.set_hovered(self.hover_row_at_client(client_x, client_y));
    }

    /// 鼠标移动：同坐标的重复消息（键盘挪高亮后系统补来的移动）不覆盖键盘选中项。
    fn on_mouse_move(&self, client_x: i32, client_y: i32) {
        self.track_mouse_leave();
        if self.last_mouse.replace(Some((client_x, client_y))) != Some((client_x, client_y)) {
            self.update_hover_client(client_x, client_y);
        }
    }

    fn on_mouse_leave(&self) {
        self.last_mouse.set(None);
        self.set_hovered(None);
    }

    fn click_client(&self, client_x: i32, client_y: i32) {
        let x = client_x - self.layout.margin;
        let y = client_y - self.layout.margin;
        if let Some(row) = self.layout.row_at(x, y)
            && let Some(action) = ITEMS[row].action
        {
            self.finish(Outcome::Chosen(action));
        }
    }

    fn move_highlight(&self, down: bool) {
        let selectable: Vec<usize> = ITEMS
            .iter()
            .enumerate()
            .filter(|(_, item)| item.action.is_some())
            .map(|(index, _)| index)
            .collect();
        if selectable.is_empty() {
            return;
        }
        let position = self
            .hovered
            .get()
            .and_then(|row| selectable.iter().position(|&index| index == row));
        let next = match (position, down) {
            (Some(position), true) => selectable[(position + 1) % selectable.len()],
            (Some(position), false) => {
                selectable[(position + selectable.len() - 1) % selectable.len()]
            }
            (None, true) => selectable[0],
            (None, false) => *selectable.last().unwrap_or(&selectable[0]),
        };
        self.set_hovered(Some(next));
    }

    fn on_key(&self, vk: u16) {
        if vk == VK_ESCAPE.0 {
            self.finish(Outcome::Dismissed);
        } else if vk == VK_UP.0 || vk == VK_DOWN.0 {
            self.move_highlight(vk == VK_DOWN.0);
        } else if vk == VK_RETURN.0
            && let Some(row) = self.hovered.get()
            && let Some(action) = ITEMS[row].action
        {
            self.finish(Outcome::Chosen(action));
        }
    }

    fn on_dismiss_message(&self) {
        if self.pending_mouse_up.get() {
            // 外面按下了：先把菜单藏起来，嵌套循环等配对的抬起被钩子吞掉再收场。
            self.uninstall_key_hook();
            let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        } else {
            self.finish(Outcome::Dismissed);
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
        match unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook_proc), None, 0) } {
            Ok(hook) => self.mouse_hook.set(Some(hook)),
            Err(error) => log(&format!("托盘菜单鼠标钩子安装失败：{error}")),
        }
        match unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(key_hook_proc), None, 0) } {
            Ok(hook) => self.key_hook.set(Some(hook)),
            Err(error) => log(&format!("托盘菜单键盘钩子安装失败：{error}")),
        }
    }

    fn uninstall_hooks(&self) {
        if let Some(hook) = self.mouse_hook.take() {
            let _ = unsafe { UnhookWindowsHookEx(hook) };
        }
        self.uninstall_key_hook();
    }

    fn uninstall_key_hook(&self) {
        if let Some(hook) = self.key_hook.take() {
            let _ = unsafe { UnhookWindowsHookEx(hook) };
        }
    }

    /// 内容区在屏幕上的矩形（物理像素）。
    fn content_screen_rect(&self) -> (i32, i32, i32, i32) {
        let (left, top) = self.content_pos.get();
        (
            left,
            top,
            self.layout.content_width,
            self.layout.content_height,
        )
    }

    /// 全局鼠标钩子：菜单外按下吞掉并投「收起」；配对抬起在藏起后吞掉并结束循环。
    fn on_global_mouse(&self, message: u32, point: POINT) -> bool {
        if self.outcome.get().is_some() {
            return false;
        }
        if self.pending_mouse_up.get() {
            match message {
                WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP => {
                    self.pending_mouse_up.set(false);
                    self.finish(Outcome::Dismissed);
                    return true;
                }
                WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => return true,
                _ => return false,
            }
        }
        let (left, top, width, height) = self.content_screen_rect();
        let inside =
            point.x >= left && point.x < left + width && point.y >= top && point.y < top + height;
        match message {
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
                if inside {
                    if message == WM_LBUTTONDOWN {
                        return false;
                    }
                    self.pending_mouse_up.set(true);
                    self.post(WM_MENU_DISMISS);
                    true
                } else {
                    self.pending_mouse_up.set(true);
                    self.post(WM_MENU_DISMISS);
                    true
                }
            }
            _ => false,
        }
    }

    /// 全局键盘钩子：Esc 收起，上下挪高亮（带滑动），回车选当前项。
    fn on_global_key(&self, vk: u16, key_down: bool, key_up: bool) -> bool {
        if key_up {
            if self.swallow_key_up.get() == Some(u32::from(vk)) {
                self.swallow_key_up.set(None);
                return true;
            }
            return false;
        }
        if !key_down || self.outcome.get().is_some() || modifiers_down() {
            return false;
        }
        let handled = vk == VK_ESCAPE.0 || vk == VK_UP.0 || vk == VK_DOWN.0 || vk == VK_RETURN.0;
        if !handled {
            return false;
        }
        self.swallow_key_up.set(Some(u32::from(vk)));
        let _ = unsafe {
            PostMessageW(
                Some(self.hwnd),
                WM_MENU_KEY,
                WPARAM(usize::from(vk)),
                LPARAM(0),
            )
        };
        true
    }
}

fn active_state() -> Option<Rc<MenuState>> {
    ACTIVE.with(|active| active.borrow().clone())
}

fn with_state(hwnd: HWND, act: impl FnOnce(&MenuState)) {
    if let Some(state) = active_state()
        && state.hwnd == hwnd
    {
        act(&state);
    }
}

/// 菜单相对点击位置的摆放：默认下方，下面放不下翻到上方；横向 / 纵向都夹进工作区。
fn place_in(anchor: POINT, content: (i32, i32), work: RECT, gap: i32) -> (i32, i32) {
    let max_x = (work.right - content.0).max(work.left);
    let x = anchor.x.clamp(work.left, max_x);
    let max_y = (work.bottom - content.1).max(work.top);
    let below = anchor.y + gap;
    let above = anchor.y - gap - content.1;
    let y = if below + content.1 <= work.bottom {
        below.clamp(work.top, max_y)
    } else if above >= work.top {
        above
    } else {
        max_y
    };
    (x, y)
}

fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

fn eased_progress(elapsed: Duration, total_ms: u64) -> Option<f32> {
    let total = Duration::from_millis(total_ms);
    if elapsed >= total {
        return None;
    }
    Some(ease_out_cubic(elapsed.as_secs_f32() / total.as_secs_f32()))
}

fn lerp_rect(from: RECT, to: RECT, t: f32) -> RECT {
    let t = t.clamp(0.0, 1.0);
    let edge = |a: i32, b: i32| (a as f32 + (b - a) as f32 * t).round() as i32;
    RECT {
        left: edge(from.left, to.left),
        top: edge(from.top, to.top),
        right: edge(from.right, to.right),
        bottom: edge(from.bottom, to.bottom),
    }
}

fn modifiers_down() -> bool {
    [VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN]
        .into_iter()
        .any(|key| unsafe { GetAsyncKeyState(i32::from(key.0)) } < 0)
}

unsafe extern "system" fn mouse_hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let event = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
        if let Some(state) = active_state()
            && state.on_global_mouse(wparam.0 as u32, event.pt)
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
        if let Some(state) = active_state()
            && state.on_global_key(event.vkCode as u16, key_down, key_up)
        {
            return LRESULT(1);
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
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
                with_state(hwnd, |state| {
                    hit = state.layout.content_hit(point.x, point.y)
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
            with_state(hwnd, |state| state.on_mouse_move(x, y));
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            with_state(hwnd, |state| state.on_mouse_leave());
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = client_x(lparam);
            let y = client_y(lparam);
            with_state(hwnd, |state| state.click_client(x, y));
            LRESULT(0)
        }
        WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
            with_state(hwnd, |state| state.finish(Outcome::Dismissed));
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_ID => {
            with_state(hwnd, MenuState::on_timer);
            LRESULT(0)
        }
        WM_MENU_DISMISS => {
            with_state(hwnd, MenuState::on_dismiss_message);
            LRESULT(0)
        }
        WM_MENU_KEY => {
            with_state(hwnd, |state| state.on_key(wparam.0 as u16));
            LRESULT(0)
        }
        WM_MENU_FINISH => LRESULT(0),
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::{ease_out_cubic, eased_progress, lerp_rect, place_in};
    use windows::Win32::Foundation::{POINT, RECT};

    fn work() -> RECT {
        RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        }
    }

    /// 托盘在屏幕底部：菜单默认翻到点击位置上方；靠近右边时向左夹进工作区。
    #[test]
    fn tray_menu_opens_above_the_click_and_clamps_to_the_work_area() {
        let placed = place_in(POINT { x: 1800, y: 1030 }, (200, 124), work(), 2);
        assert_eq!(placed, (1720, 904));
        assert!(placed.1 + 124 <= 1030, "菜单贴在点击位置上方");
    }

    #[test]
    fn placement_prefers_below_when_there_is_room() {
        assert_eq!(
            place_in(POINT { x: 100, y: 100 }, (200, 120), work(), 2),
            (100, 102)
        );
    }

    /// 高亮滑动与候选窗口 / 工具菜单同一套缓动：中点已过半，到时长后返回 None。
    #[test]
    fn slide_eases_out_and_stops_at_the_duration() {
        assert_eq!(eased_progress(std::time::Duration::ZERO, 150), Some(0.0));
        let middle = eased_progress(std::time::Duration::from_millis(75), 150).unwrap();
        assert!(middle > 0.5, "ease-out 中点应过半：{middle}");
        assert_eq!(
            eased_progress(std::time::Duration::from_millis(150), 150),
            None
        );
        assert_eq!(ease_out_cubic(0.0), 0.0);
        assert_eq!(ease_out_cubic(1.0), 1.0);
        let from = RECT {
            left: 4,
            top: 8,
            right: 156,
            bottom: 35,
        };
        let to = RECT {
            left: 4,
            top: 35,
            right: 156,
            bottom: 62,
        };
        let mid = lerp_rect(from, to, 0.5);
        assert_eq!(mid.top, 22);
        assert_eq!(mid.bottom, 49);
    }
}
