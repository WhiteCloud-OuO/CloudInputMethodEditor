//! 状态条的摆放状态与点击分发：窗口过程按 HWND 查到它，拖动结束记位置、点击按格分发动作（[`StatusAction`]）。

mod action;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

use cloud_ui_render::Region;
use cloudime_platform::InputScheme;

pub(super) use self::action::StatusAction;
use super::menu::PopupMenu;
use super::tooltip::Tooltip;
use crate::dispatch::StatusEvent;
use crate::ui::StatusEvents;

/// 窗口过程也要读写的摆放状态，经 `PLACEMENTS` 按 HWND 查到。
pub(super) struct Placement {
    /// 状态条窗口。
    pub(super) hwnd: HWND,

    /// 上次合成用的阴影留白，拖动结束时从窗口矩形反推内容左上角用；点击时把客户区坐标换成内容坐标。
    pub(super) margin: Cell<i32>,

    /// 内容左上角的屏幕坐标（物理像素）；`None` 表示还没摆放过。
    pub(super) pos: Cell<Option<(i32, i32)>>,

    /// 上次画出的图标**区域**（内容坐标，像素）与动作，从左到右；点击按坐标落进哪个区域。
    /// 每个图标一个区域（`name` 是图标名，如 `ch` / `options`），拖它们都是拖整块状态条。
    pub(super) regions: RefCell<Vec<(Region, StatusAction)>>,

    /// Caps Lock 亮着没有：窗口过程的定时器盯着它，「中 / 英」按钮据此换成「A」图标。
    pub(super) caps: Cell<bool>,

    /// 前台全屏、暂时收起了（见 [`super::fullscreen`]）。
    pub(super) fullscreen_hidden: Cell<bool>,

    /// 用户开了「自动隐藏悬浮工具栏」没有；独占全屏不受它影响，始终收。
    pub(super) auto_hide_fullscreen: Cell<bool>,

    /// 当前输入方案：中 / 英按钮右键菜单据此打勾。
    pub(super) input_scheme: Cell<InputScheme>,

    /// 工具按钮 / 中英按钮的自绘弹出菜单（建不出来就没有）。
    menu: Option<Rc<PopupMenu>>,

    /// 状态条图标的悬停提示窗。
    pub(super) tooltip: Option<Rc<Tooltip>>,

    /// 点格 / 拖动结束回给 Router（也供菜单项闭包共用）。
    events: Rc<dyn Fn(StatusEvent)>,
}

impl Placement {
    pub(super) fn new(
        hwnd: HWND,
        margin: i32,
        events: StatusEvents,
        menu: Option<Rc<PopupMenu>>,
        tooltip: Option<Rc<Tooltip>>,
    ) -> Self {
        let events: Rc<dyn Fn(StatusEvent)> = Rc::new(events);
        Self {
            hwnd,
            margin: Cell::new(margin),
            pos: Cell::new(None),
            regions: RefCell::new(Vec::new()),
            caps: Cell::new(super::caps_lock_on()),
            fullscreen_hidden: Cell::new(false),
            auto_hide_fullscreen: Cell::new(false),
            input_scheme: Cell::new(InputScheme::default()),
            menu,
            tooltip,
            events,
        }
    }

    pub(super) fn tooltip_on_mouse_move(&self, client_x: i32, client_y: i32) {
        let Some(tooltip) = &self.tooltip else {
            return;
        };
        // 工具 / 输入方案弹出菜单开着时暂时屏蔽悬停提示，免得在菜单旁边又冒出来。
        if self.menu.as_ref().is_some_and(|menu| menu.is_open()) {
            tooltip.close();
            return;
        }
        let Some(origin) = self.pos.get() else {
            return;
        };
        let margin = self.margin.get();
        tooltip.pointer_at(client_x - margin, client_y - margin, origin);
    }

    pub(super) fn tooltip_on_mouse_leave(&self) {
        if let Some(tooltip) = &self.tooltip {
            tooltip.pointer_left();
        }
    }

    pub(super) fn tooltip_close(&self) {
        if let Some(tooltip) = &self.tooltip {
            tooltip.close();
        }
    }

    pub(super) fn set_input_scheme(&self, scheme: InputScheme) {
        self.input_scheme.set(scheme);
    }

    /// 收起工具 / 输入方案弹出菜单（状态条收起 / 被全屏自动隐藏时联动）。
    pub(super) fn hide_menu(&self) {
        if let Some(menu) = &self.menu {
            menu.hide();
        }
    }

    /// 悬浮工具栏内容区的屏幕矩形（窗口矩形扣掉阴影留白）。
    fn toolbar_content_rect(&self) -> Option<RECT> {
        let mut rect = RECT::default();
        unsafe { GetWindowRect(self.hwnd, &mut rect) }
            .ok()
            .map(|_| {
                let margin = self.margin.get();
                RECT {
                    left: rect.left + margin,
                    top: rect.top + margin,
                    right: rect.right - margin,
                    bottom: rect.bottom - margin,
                }
            })
    }

    /// 拖动结束：从窗口矩形反推内容左上角，记下并交给 Router 写回配置。
    pub(super) fn on_moved(&self) {
        let mut rect = RECT::default();
        if unsafe { GetWindowRect(self.hwnd, &mut rect) }.is_ok() {
            let margin = self.margin.get();
            let x = rect.left + margin;
            let y = rect.top + margin;
            self.pos.set(Some((x, y)));
            (self.events)(StatusEvent::Moved(x, y));
        }
    }

    /// 单击：`client_x` / `client_y` 是客户区坐标（像素）。
    pub(super) fn on_click(&self, client_x: i32, client_y: i32) {
        let x = (client_x - self.margin.get()) as f32;
        let y = (client_y - self.margin.get()) as f32;
        let action = self
            .regions
            .borrow()
            .iter()
            .find(|(region, _)| region.contains(x, y))
            .map(|(_, action)| *action);
        match action {
            Some(StatusAction::ToggleLang) => (self.events)(StatusEvent::ToggleLang),
            Some(StatusAction::TogglePunctuation) => (self.events)(StatusEvent::TogglePunctuation),
            Some(StatusAction::ToggleCharWidthType) => {
                (self.events)(StatusEvent::ToggleCharWidthType);
            }
            Some(StatusAction::ToggleSimpTrad) => (self.events)(StatusEvent::ToggleSimpTrad),
            Some(StatusAction::OpenOptions) => crate::ui::open_settings(),
            // 「工具」：弹出 tools.list 里登记的工具菜单，选了就起它。把状态条内容矩形也传过去，
            // 让菜单尽量贴在工具栏上方 / 下方，不压住工具栏本身。
            Some(StatusAction::OpenWidgets) => {
                if let Some(menu) = &self.menu {
                    super::tools::show_menu(menu, self.toolbar_content_rect());
                }
            }
            // 「特殊字符」：起随包带的特殊字符输入器（exe 旁 SpecialSymbolsInserter.exe）
            Some(StatusAction::OpenSpecChars) => crate::ui::open_spec_chars(),
            None => {}
        }
    }

    /// 右键单击：目前第一颗「中 / 英」按钮弹输入方案菜单，其余按钮不弹。
    pub(super) fn on_right_click(&self, client_x: i32, client_y: i32) {
        self.tooltip_close();
        let x = (client_x - self.margin.get()) as f32;
        let y = (client_y - self.margin.get()) as f32;
        let action = self
            .regions
            .borrow()
            .iter()
            .find(|(region, _)| region.contains(x, y))
            .map(|(_, action)| *action);
        if action != Some(StatusAction::ToggleLang) {
            return;
        }
        if let Some(menu) = &self.menu {
            super::scheme::show_menu(
                menu,
                self.input_scheme.get(),
                self.toolbar_content_rect(),
                &self.events,
            );
        }
    }
}
