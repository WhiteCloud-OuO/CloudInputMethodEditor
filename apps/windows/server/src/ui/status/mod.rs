//! 悬浮状态条：桌面上常驻、可拖动的浮条，画一排图标按钮。
//! 按钮来自 exe 旁 `data\icons-arrangement.cfg`（排布见 [`arrangement`]），由云朵渲染器画（[`cloud_ui::painter`]）。
//!
//! 按下鼠标先 `DragDetect`：挪出拖动阈值就交给系统的移动循环（`WM_NCLBUTTONDOWN` + `HTCAPTION`），
//! 结束时 `WM_EXITSIZEMOVE` 报新位置；没挪就是点击，按 x 落进哪个按钮（[`placement`]）。
//! `WM_MOUSEACTIVATE` 回 `MA_NOACTIVATE` 不抢焦点。Caps Lock 亮灭要换图标，另有一个短定时器盯着，
//! 变了就请 UI 线程的消息循环重画一次（窗口过程手上只有摆放状态，画不了）。

mod arrangement;
mod fullscreen;
mod menu;
mod placement;
mod scheme;
mod tools;
mod tooltip;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    DragDetect, GetKeyState, ReleaseCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
    VK_CAPITAL,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, GetCursorPos, GetWindowRect, HTCAPTION, HTCLIENT, IDC_ARROW, IsWindowVisible,
    KillTimer, LoadCursorW, MA_NOACTIVATE, PostThreadMessageW, SendMessageW, SetTimer,
    WM_EXITSIZEMOVE, WM_LBUTTONDOWN, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCHITTEST,
    WM_NCLBUTTONDOWN, WM_RBUTTONUP, WM_TIMER,
};
use windows::core::{PCWSTR, Result, w};

use cloud_ui_render::{HitRect, HitShape, Region, StatusCell};

use self::arrangement::{Arrangement, ButtonState};
use self::menu::PopupMenu;
use self::placement::{Placement, StatusAction};
use self::tooltip::Tooltip;
use super::StatusEvents;
use super::WM_STATUS_CAPS;
use crate::dispatch::{StatusItems, StatusView};
use cloud_ui::independent_window_template::IndependentWindowTemplate;
use cloud_ui::layered;
use cloud_ui::monitor;
use cloud_ui::painter::SharedPainter;
use cloud_ui::window_class::WindowClass;
use cloudime_platform::SwitchShiftSide;

const CLASS_NAME: PCWSTR = w!("CloudIMEStatusBar");
static CLASS: WindowClass = WindowClass::new();

/// 状态条与屏幕边缘的间隙（逻辑像素）。
const EDGE_GAP: i32 = 8;

/// Caps Lock 的检查间隔（毫秒）：只读一次键盘状态，换图标要跟手，比全屏那个 1 秒的密。
const CAPS_INTERVAL_MS: u32 = 250;

/// 状态条窗口上 Caps Lock 检查的定时器编号（[`fullscreen::TIMER_ID`] 是 1）。
const CAPS_TIMER_ID: usize = 2;

/// 状态切换提示只显示悬浮工具栏的前四个按钮：中 / 英、全 / 半角、中 / 西文标点、简 / 繁。
pub(super) const TIP_BUTTONS: usize = 4;

/// 图标名 → 点击动作（`icons-arrangement.cfg` 的 `button=`）。同一个按钮的几个状态名指向同一个动作，
/// 状态条上按钮的顺序与显隐由 cfg 的 `pos` 决定，这里只回答「这个图标名意味着什么」。
const ACTIONS: [(&str, StatusAction); 12] = [
    ("ch", StatusAction::ToggleLang),
    ("en", StatusAction::ToggleLang),
    ("caps", StatusAction::ToggleLang),
    ("half", StatusAction::ToggleCharWidthType),
    ("full", StatusAction::ToggleCharWidthType),
    ("ch_marks", StatusAction::TogglePunctuation),
    ("en_marks", StatusAction::TogglePunctuation),
    ("simp_ch", StatusAction::ToggleSimpTrad),
    ("trad_ch", StatusAction::ToggleSimpTrad),
    ("options", StatusAction::OpenOptions),
    ("widgets", StatusAction::OpenWidgets),
    ("spec_chars", StatusAction::OpenSpecChars),
];

thread_local! {
    /// 本线程活着的状态条：HWND → 摆放状态。窗口过程按 HWND 查，查不到（已析构）就忽略。
    static PLACEMENTS: RefCell<HashMap<isize, Rc<Placement>>> = RefCell::new(HashMap::new());
}

/// 悬浮状态条窗口。
pub(super) struct StatusBar {
    hwnd: HWND,

    /// 最近一次要显示的内容；还没显示过时为 `None`。
    data: RefCell<Option<StatusView>>,

    /// 上次用的 DPI。
    dpi: Cell<u32>,

    /// 摆放状态，与窗口过程共享。
    placement: Rc<Placement>,

    /// 云朵渲染器；`None` 不绘制（字体库加载失败）。
    painter: SharedPainter,

    /// 图标按钮的排布（exe 旁 `data\icons-arrangement.cfg`，改动后重绘时重读）。
    arrangement: RefCell<Arrangement>,

    /// 独立窗口模板：注册窗口类、建分层窗，Drop 时销毁（放最后：提示窗先拆，再销毁宿主窗）。
    _template: IndependentWindowTemplate,
}

impl StatusBar {
    /// 建一个隐藏的状态条窗口。
    pub(super) fn new(events: StatusEvents, painter: SharedPainter) -> Result<Self> {
        let template = IndependentWindowTemplate::new(
            &CLASS,
            CLASS_NAME,
            w!("悬浮工具栏"),
            wndproc,
            false,
            Some(unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default()),
        )?;
        template.set_top_most(true);
        let hwnd = template.hwnd();
        let dpi = unsafe { GetDpiForSystem() }.max(96);
        let menu = match PopupMenu::new(painter.clone()) {
            Ok(menu) => Some(Rc::new(menu)),
            Err(error) => {
                tracing::warn!(%error, "建工具菜单窗口失败，工具按钮将不弹菜单");
                None
            }
        };
        let tooltip = Some(Rc::new(Tooltip::new(hwnd, painter.clone())));
        let placement = Rc::new(Placement::new(
            hwnd,
            layered::shadow_margin(dpi),
            events,
            menu,
            tooltip,
        ));
        PLACEMENTS.with(|map| map.borrow_mut().insert(hwnd.0 as isize, placement.clone()));
        Ok(Self {
            hwnd,
            data: RefCell::new(None),
            dpi: Cell::new(dpi),
            placement,
            painter,
            arrangement: RefCell::new(Arrangement::load()),
            _template: template,
        })
    }

    /// 显示 / 更新：按记住的位置（首次用 `view.anchor`，都没有就右下角）摆放并重绘。
    pub(super) fn update(&self, view: StatusView) {
        if self.placement.pos.get().is_none() {
            self.placement.pos.set(view.anchor);
        }
        *self.data.borrow_mut() = Some(view);
        self.sync_dpi();
        self.render();
    }

    pub(super) fn hide(&self) {
        self.placement.tooltip_close();
        self.placement.hide_menu();
        let _ = unsafe { KillTimer(Some(self.hwnd), CAPS_TIMER_ID) };
        fullscreen::hide(self.hwnd, &self.placement.fullscreen_hidden);
    }

    /// 刷新 DPI。DPI 优先取所在位置显示器的，理由同候选窗口（#146）。
    fn sync_dpi(&self) {
        let monitor_dpi = self
            .placement
            .pos
            .get()
            .and_then(|(x, y)| monitor::dpi_near(POINT { x, y }));
        let dpi = match (monitor_dpi, unsafe { GetDpiForWindow(self.hwnd) }) {
            (Some(dpi), _) => dpi,
            (None, 0) => self.dpi.get(),
            (None, dpi) => dpi,
        };
        self.dpi.set(dpi);
    }

    /// 悬浮工具栏当前窗口矩形（物理像素）；隐藏时返回 `None`。
    pub(super) fn window_rect(&self) -> Option<RECT> {
        if !unsafe { IsWindowVisible(self.hwnd).as_bool() } {
            return None;
        }
        let mut rect = RECT::default();
        unsafe { GetWindowRect(self.hwnd, &mut rect) }.ok()?;
        Some(rect)
    }

    /// 渲染器要的一排按钮：按 cfg 的 `pos` 从左到右，每个按钮按当前状态挑图标；`limit` 只取前几个
    /// （状态切换提示只要前四个），画满状态条时传 [`TIP_BUTTONS`] 之外的大数（`usize::MAX`）。
    /// `items` 只有提示窗（[`Self::status_cells`] 的调用方 [`StatusIcons::cells`]）才传：
    /// `全部状态` 是 [`StatusItems::all()`]、`仅切换项` 只放变的那几项；悬浮状态条传 `None`
    /// —— 它要画满 cfg 里全部按钮（含设置 / 小组件 / 符号这几颗），不能跟着提示过滤。
    fn status_cells(
        view: &StatusView,
        arrangement: &Arrangement,
        caps: bool,
        limit: usize,
        items: Option<StatusItems>,
    ) -> Vec<StatusCell> {
        let state = Self::button_state(view, caps);
        arrangement
            .buttons
            .iter()
            .filter(|button| match items {
                None => true,
                Some(items) => action_item(button.action).is_some_and(|item| items.contains(item)),
            })
            .take(limit)
            .map(|button| StatusCell::icon(button.svg(&state)))
            .collect()
    }

    /// 这一拍按钮的显示状态（画图标与起区域名共用）。
    fn button_state(view: &StatusView, caps: bool) -> ButtonState {
        ButtonState {
            english: view.english,
            caps,
            full_width_punctuation: view.full_width_punctuation,
            full_width_chars: view.full_width_chars,
            traditional: view.traditional,
        }
    }

    /// 画好贴上并显示；顺带记下各按钮边界给点击用。没有可画的按钮、渲染不出来就隐藏。
    ///
    /// Caps Lock 变了（窗口过程的定时器报来）也走这里：重画一遍。
    pub(super) fn render(&self) {
        let view = *self.data.borrow();
        let Some(view) = view else {
            self.hide();
            return;
        };
        self.placement.set_input_scheme(view.input_scheme);
        let mut arrangement = self.arrangement.borrow_mut();
        if arrangement.refresh() {
            tracing::info!(buttons = arrangement.buttons.len(), "状态条图标排布已重读");
        }
        let cells = Self::status_cells(
            &view,
            &arrangement,
            self.placement.caps.get(),
            usize::MAX,
            None,
        );
        let rendered = match (cells.is_empty(), self.painter.borrow_mut().as_mut()) {
            (false, Some(painter)) => {
                painter.render_status(&cells, self.dpi.get(), cloud_ui::painter::StatusKind::Bar)
            }
            _ => None,
        };
        let Some(rendered) = rendered else {
            // cfg 里一个按钮都没有（读不到排布 / 全被 `pos=-1` 藏起来）、字体库加载失败或渲染出错
            //（已记日志）：不贴图、不显示。
            drop(arrangement);
            self.hide();
            return;
        };
        let bitmap = &rendered.rendered;
        let content = (bitmap.content_width as i32, bitmap.content_height as i32);
        if content.0 <= 0 || content.1 <= 0 {
            drop(arrangement);
            self.hide();
            return;
        }
        let margin = bitmap.content_x as i32;
        self.placement.margin.set(margin);
        // 每个图标一个区域（名字用当前显示的图标名）：点击按坐标落进哪个区域，拖它们都是拖整块状态条。
        let state = Self::button_state(&view, self.placement.caps.get());
        let height = content.1 as f32;
        let mut left = 0.0_f32;
        let regions: Vec<(Region, StatusAction)> = rendered
            .cell_edges
            .iter()
            .zip(arrangement.buttons.iter())
            .map(|(edge, button)| {
                let right = edge.round().max(left + 1.0);
                let region = Region {
                    name: button.name(&state).to_owned(),
                    shape: HitShape::Rect(HitRect::new(left, 0.0, right - left, height)),
                    combined: Vec::new(),
                    pruned: Vec::new(),
                    handlers: Vec::new(),
                    draggable: true,
                };
                left = right;
                (region, button.action)
            })
            .collect();
        *self.placement.regions.borrow_mut() = regions;
        // 悬停提示：跟点击命中用同一套格子，文字按动作给。
        if let Some(tooltip) = &self.placement.tooltip {
            let mut left = 0.0_f32;
            let tips: Vec<(i32, i32, String)> = rendered
                .cell_edges
                .iter()
                .zip(arrangement.buttons.iter().map(|button| button.action))
                .map(|(edge, action)| {
                    let right = edge.round().max(left + 1.0);
                    let tip = (
                        left as i32,
                        right as i32,
                        tip_text(action, view.switch_shift_side).to_owned(),
                    );
                    left = right;
                    tip
                })
                .collect();
            tooltip.sync(tips, content.1);
        }
        let anchor = self.anchor(content, margin);
        let updated = layered::present(
            self.hwnd,
            &bitmap.pixmap,
            (anchor.0 - margin, anchor.1 - margin),
            255,
        );
        drop(arrangement);
        if updated.is_ok() {
            self.placement
                .auto_hide_fullscreen
                .set(view.auto_hide_fullscreen);
            fullscreen::show(
                self.hwnd,
                &self.placement.fullscreen_hidden,
                view.auto_hide_fullscreen,
            );
            // Caps Lock 亮灭不经过 Server（DLL 那边按键根本没送来），只能自己盯着
            let _ = unsafe { SetTimer(Some(self.hwnd), CAPS_TIMER_ID, CAPS_INTERVAL_MS, None) };
        } else {
            self.hide();
        }
    }

    /// 内容左上角：记住的位置，没有就右下角，再夹进工作区、贴边；顺带记下。
    fn anchor(&self, content: (i32, i32), margin: i32) -> (i32, i32) {
        let anchor = self
            .placement
            .pos
            .get()
            .unwrap_or_else(|| default_anchor(content, margin));
        let anchor = clamp_anchor(anchor, content, margin);
        self.placement.pos.set(Some(anchor));
        anchor
    }
}

impl Drop for StatusBar {
    fn drop(&mut self) {
        PLACEMENTS.with(|map| map.borrow_mut().remove(&(self.hwnd.0 as isize)));
    }
}

/// 状态切换提示用的那一小排图标（悬浮工具栏的前四个）。内部自己管图标排布，与状态条互不干扰
/// —— `Arrangement` 只在本模块可见，提示窗通过它拿图标。
pub(super) struct StatusIcons {
    arrangement: Arrangement,
}

impl StatusIcons {
    pub(super) fn load() -> Self {
        Self {
            arrangement: Arrangement::load(),
        }
    }

    /// 按当前状态出一排图标；排布文件动过会重读（与状态条一样）。`items` 决定只要哪几项。
    pub(super) fn cells(
        &mut self,
        view: &StatusView,
        caps: bool,
        items: StatusItems,
    ) -> Vec<StatusCell> {
        self.arrangement.refresh();
        StatusBar::status_cells(view, &self.arrangement, caps, TIP_BUTTONS, Some(items))
    }
}

/// 这颗按钮对应状态切换提示里的哪一项（设置 / 选项 / 符号这几颗不参与提示）。
fn action_item(action: StatusAction) -> Option<StatusItems> {
    match action {
        StatusAction::ToggleLang => Some(StatusItems::LANG),
        StatusAction::ToggleCharWidthType => Some(StatusItems::CHAR_WIDTH),
        StatusAction::TogglePunctuation => Some(StatusItems::PUNCTUATION),
        StatusAction::ToggleSimpTrad => Some(StatusItems::SIMP_TRAD),
        StatusAction::OpenOptions | StatusAction::OpenWidgets | StatusAction::OpenSpecChars => None,
    }
}

/// 状态条按钮的悬停提示：功能名，第二行是快捷键（没有就只一行）。
fn tip_text(action: StatusAction, shift_side: SwitchShiftSide) -> &'static str {
    match action {
        StatusAction::ToggleLang => match shift_side {
            SwitchShiftSide::Left => "中 / 英切换\n左 Shift",
            SwitchShiftSide::Right => "中 / 英切换\n右 Shift",
            SwitchShiftSide::Both => "中 / 英切换\nShift",
        },
        StatusAction::TogglePunctuation => "中文 / 西文标点\nCtrl + Alt + 逗号",
        StatusAction::ToggleCharWidthType => "全角 / 半角字符\nShift + 空格",
        StatusAction::ToggleSimpTrad => "简体 / 繁体\nCtrl + Alt + 句号",
        StatusAction::OpenOptions => "设置",
        StatusAction::OpenWidgets => "工具",
        StatusAction::OpenSpecChars => "特殊字符输入器",
    }
}

/// 首次出现的位置：主显示器工作区右下角，留出边距与阴影。
fn default_anchor(content: (i32, i32), margin: i32) -> (i32, i32) {
    let work = monitor::primary_work_area();
    let gap = ((EDGE_GAP * margin) / 16).max(EDGE_GAP);
    (
        work.right - margin - gap - content.0,
        work.bottom - margin - gap - content.1,
    )
}

/// 把内容左上角夹进所在显示器的工作区，并吸到边上。
///
/// 只夹**内容**，不夹窗口矩形：分层窗口四周那圈透明阴影留白允许探出屏幕，
/// 否则内容会永远离屏幕边缘差一个阴影宽度（拖到边上也被弹回来）。
///
/// `snap` 是阴影留白的宽度，也是吸边距离：系统拖动不允许窗口**顶边**越过屏幕顶边
/// （左 / 右 / 下可以整窗出去），所以上边最远只能拖到「工作区上边 + 阴影宽度」；
/// 离边缘不足一个阴影宽度就吸到边上，四边手感一致。
fn clamp_anchor(anchor: (i32, i32), content: (i32, i32), snap: i32) -> (i32, i32) {
    let work = monitor::work_area_near(POINT {
        x: anchor.0,
        y: anchor.1,
    });
    clamp_in(work, anchor, content, snap)
}

/// [`clamp_anchor`] 的纯函数部分（工作区给死，便于单测）。
fn clamp_in(work: RECT, anchor: (i32, i32), content: (i32, i32), snap: i32) -> (i32, i32) {
    (
        snap_axis(
            anchor.0,
            work.left,
            (work.right - content.0).max(work.left),
            snap,
        ),
        snap_axis(
            anchor.1,
            work.top,
            (work.bottom - content.1).max(work.top),
            snap,
        ),
    )
}

/// 夹进 `[min, max]`，离两端不足 `snap` 时吸到那一端。
fn snap_axis(value: i32, min: i32, max: i32, snap: i32) -> i32 {
    let value = value.clamp(min, max);
    if value - min <= snap {
        min
    } else if max - value <= snap {
        max
    } else {
        value
    }
}

/// Caps Lock 亮着没有：与语言栏按钮同一套判定（低位为 1 表示锁定键亮着）。
fn caps_lock_on() -> bool {
    let state = unsafe { GetKeyState(VK_CAPITAL.0 as i32) };
    state & 1 != 0
}

fn placement_of(hwnd: HWND) -> Option<Rc<Placement>> {
    // clone 出来放开借用，再调回调。
    PLACEMENTS.with(|map| map.borrow().get(&(hwnd.0 as isize)).cloned())
}

/// 鼠标移出状态条时收到 `WM_MOUSELEAVE`（系统只报一次，每次 `WM_MOUSEMOVE` 都要重新登记）。
fn track_mouse_leave(hwnd: HWND) {
    let mut track = TRACKMOUSEEVENT {
        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE,
        hwndTrack: hwnd,
        dwHoverTime: 0,
    };
    let _ = unsafe { TrackMouseEvent(&mut track) };
}

/// 按下：拖动交给系统移动循环，没拖就是点击；点击不激活；拖动结束报位置。
unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_NCHITTEST => LRESULT(HTCLIENT as isize),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_MOUSEMOVE => {
            if let Some(placement) = placement_of(hwnd) {
                track_mouse_leave(hwnd);
                let x = (lparam.0 & 0xFFFF) as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                placement.tooltip_on_mouse_move(x, y);
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            if let Some(placement) = placement_of(hwnd) {
                placement.tooltip_on_mouse_leave();
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            if let Some(placement) = placement_of(hwnd) {
                placement.tooltip_close();
            }
            let mut point = POINT::default();
            let _ = unsafe { GetCursorPos(&mut point) };
            if unsafe { DragDetect(hwnd, point) }.as_bool() {
                let _ = unsafe { ReleaseCapture() };
                unsafe {
                    SendMessageW(
                        hwnd,
                        WM_NCLBUTTONDOWN,
                        Some(WPARAM(HTCAPTION as usize)),
                        Some(LPARAM(0)),
                    )
                };
            } else if let Some(placement) = placement_of(hwnd) {
                // lparam 低 16 位是客户区 x、高 16 位是 y（都有符号）。
                let x = (lparam.0 & 0xFFFF) as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                placement.on_click(x, y);
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            if let Some(placement) = placement_of(hwnd) {
                let x = (lparam.0 & 0xFFFF) as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                placement.on_right_click(x, y);
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == fullscreen::TIMER_ID => {
            if let Some(placement) = placement_of(hwnd) {
                fullscreen::on_timer(
                    hwnd,
                    &placement.fullscreen_hidden,
                    placement.auto_hide_fullscreen.get(),
                );
                if placement.fullscreen_hidden.get() {
                    placement.tooltip_close();
                    placement.hide_menu();
                }
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == tooltip::TIMER_ID => {
            if let Some(placement) = placement_of(hwnd)
                && let Some(tooltip) = &placement.tooltip
            {
                tooltip.advance();
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == CAPS_TIMER_ID => {
            if let Some(placement) = placement_of(hwnd) {
                let caps = caps_lock_on();
                if caps != placement.caps.get() {
                    placement.caps.set(caps);
                    // 重画要状态条那半边（窗口过程手上只有摆放状态），交给 UI 线程的消息循环
                    let _ = unsafe {
                        PostThreadMessageW(
                            GetCurrentThreadId(),
                            WM_STATUS_CAPS,
                            WPARAM(0),
                            LPARAM(0),
                        )
                    };
                }
            }
            LRESULT(0)
        }
        WM_EXITSIZEMOVE => {
            if let Some(placement) = placement_of(hwnd) {
                placement.on_moved();
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试里的阴影留白（也是吸边距离）。
    const SNAP: i32 = 16;

    fn work() -> RECT {
        RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        }
    }

    #[test]
    fn the_content_sits_flush_with_the_work_area_edge() {
        assert_eq!(clamp_in(work(), (-30, 500), (200, 40), SNAP), (0, 500));
        assert_eq!(clamp_in(work(), (1900, 500), (200, 40), SNAP), (1720, 500));
        assert_eq!(clamp_in(work(), (500, -12), (200, 40), SNAP), (500, 0));
        assert_eq!(clamp_in(work(), (500, 1030), (200, 40), SNAP), (500, 1000));
    }

    #[test]
    fn a_drop_within_one_shadow_width_of_the_edge_snaps_to_it() {
        // 系统拖动只能把窗口顶边拖到 0，内容最多到 16；不吸就永远差一个阴影宽度。
        assert_eq!(clamp_in(work(), (500, 16), (200, 40), SNAP), (500, 0));
        assert_eq!(clamp_in(work(), (16, 500), (200, 40), SNAP), (0, 500));
        assert_eq!(clamp_in(work(), (1704, 500), (200, 40), SNAP), (1720, 500));
        assert_eq!(clamp_in(work(), (500, 984), (200, 40), SNAP), (500, 1000));
    }

    #[test]
    fn an_anchor_away_from_the_edges_is_kept() {
        assert_eq!(clamp_in(work(), (812, 300), (200, 40), SNAP), (812, 300));
        assert_eq!(clamp_in(work(), (500, 17), (200, 40), SNAP), (500, 17));
    }

    #[test]
    fn a_monitor_left_of_the_primary_also_clamps() {
        let left = RECT {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1040,
        };
        assert_eq!(clamp_in(left, (-2000, 500), (200, 40), SNAP), (-1920, 500));
        assert_eq!(clamp_in(left, (-150, 500), (200, 40), SNAP), (-200, 500));
    }

    #[test]
    fn content_wider_than_the_work_area_starts_at_the_left_edge() {
        assert_eq!(clamp_in(work(), (100, 0), (4000, 40), SNAP), (0, 0));
    }
}
