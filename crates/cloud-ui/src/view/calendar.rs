//! 日期选择：下拉式按钮 + 辅助日历窗口（自绘面板）。
//!
//! 用法与 [`ComboBox`](super::ComboBox) 相同：
//!
//! ```ignore
//! // 状态
//! calendar: cloud_ui::CalendarBox,
//!
//! // update
//! self.calendar.sync();
//! for event in ctx.events() {
//!     self.calendar.handle(ctx, event);
//! }
//! if let Some(date) = self.calendar.take_changed() {
//!     // 用户选了新的一天
//! }
//!
//! // view
//! self.calendar.view(&mut view);
//! ```
//!
//! 按钮是 `drop_down_button`（强制 `editable = false`）；展开后是一个 `no_activate`
//! 辅助窗口，内容是一块 [`View::self_drawing_panel`](super::View::self_drawing_panel) 自绘面板：月份标题、
//! 上一月 / 下一月、星期行与 6 行日期。点空白处 / Esc / 点回主窗口 / 失焦都会收起。

use std::cell::RefCell;
use std::rc::Rc;

use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetForegroundWindow, GetWindowRect, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
    SetWindowPos,
};

use cloud_ui_core::{NodeId, Rect};
use cloud_ui_render::{Color, FontSlot};

use crate::app::{AppEvent, Application, Context, WindowId, WindowOptions};
use crate::monitor;
use crate::render_settings::RenderSettings;
use crate::view::{
    DropDownButtonStyle, SelfDrawingPanelContext, SelfDrawingPanelStyle, SelfDrawingPanelText,
    Theme, View,
};

/// 星期；`CalendarStyle::week_start` 用它决定每行从哪天开始。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Weekday {
    Monday,
    Tuesday,
    Wednesday,
    Thursday,
    Friday,
    Saturday,
    Sunday,
}

impl Weekday {
    /// 周一为 0、周日为 6 的下标（`weekday_labels` 用这个顺序）。
    pub const fn index(self) -> usize {
        match self {
            Self::Monday => 0,
            Self::Tuesday => 1,
            Self::Wednesday => 2,
            Self::Thursday => 3,
            Self::Friday => 4,
            Self::Saturday => 5,
            Self::Sunday => 6,
        }
    }

    const fn from_sunday_index(index: i64) -> Self {
        match index.rem_euclid(7) {
            0 => Self::Sunday,
            1 => Self::Monday,
            2 => Self::Tuesday,
            3 => Self::Wednesday,
            4 => Self::Thursday,
            5 => Self::Friday,
            _ => Self::Saturday,
        }
    }
}

/// 一个公历日期（年 / 月 / 日，本地时区）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CalendarDate {
    pub year: i32,
    pub month: u32,
    pub day: u32,
}

impl CalendarDate {
    /// 校验后的日期；月 / 日越界或不是闰年 2 月 29 日时返回 `None`。
    pub fn new(year: i32, month: u32, day: u32) -> Option<Self> {
        if !(1..=12).contains(&month) || day == 0 || day > days_in_month(year, month) {
            return None;
        }
        Some(Self { year, month, day })
    }

    /// 本地时区的今天。
    pub fn today() -> Self {
        #[cfg(windows)]
        {
            let time = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
            Self::new(time.wYear as i32, time.wMonth as u32, time.wDay as u32).unwrap_or(Self {
                year: 1970,
                month: 1,
                day: 1,
            })
        }
        #[cfg(not(windows))]
        {
            let days = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_secs() / 86_400);
            let (year, month, day) = civil_from_days(days as i64);
            Self { year, month, day }
        }
    }

    /// 解析 `YYYY-MM-DD`。
    pub fn from_iso(text: &str) -> Option<Self> {
        let mut parts = text.split('-');
        let year = parts.next()?.parse().ok()?;
        let month = parts.next()?.parse().ok()?;
        let day = parts.next()?.parse().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Self::new(year, month, day)
    }

    /// 输出 `YYYY-MM-DD`。
    pub fn to_iso(self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    /// 这一天是星期几。
    pub fn weekday(self) -> Weekday {
        let index = (days_from_civil(self.year, self.month, self.day) + 4).rem_euclid(7);
        Weekday::from_sunday_index(index)
    }

    /// 当月天数（含闰年）。
    pub fn days_in_month(self) -> u32 {
        days_in_month(self.year, self.month)
    }

    /// 往后 / 往前数 `days` 天。
    pub fn add_days(self, days: i64) -> Self {
        let (year, month, day) =
            civil_from_days(days_from_civil(self.year, self.month, self.day) + days);
        Self { year, month, day }
    }

    /// 往后 / 往前数 `months` 个月；目标月没有这一天时取月末（1 月 31 日 + 1 月 = 2 月 28/29 日）。
    pub fn add_months(self, months: i32) -> Self {
        let total = self.year * 12 + self.month as i32 - 1 + months;
        let year = total.div_euclid(12);
        let month = (total.rem_euclid(12) + 1) as u32;
        let day = self.day.min(days_in_month(year, month));
        Self { year, month, day }
    }
}

fn is_leap(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// 公历 → 1970-01-01 起的天数（Howard Hinnant 的 `days_from_civil`）。
fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let year = i64::from(year) - i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month = i64::from(month);
    let day_of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// 1970-01-01 起的天数 → 公历。
fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let days = days + 719_468;
    let era = if days >= 0 { days } else { days - 146_096 } / 146_097;
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = month_prime + if month_prime < 10 { 3 } else { -9 };
    (
        (year + i64::from(month <= 2)) as i32,
        month as u32,
        day as u32,
    )
}

/// 按钮文字：`YYYY-MM-DD`。
pub fn format_date_iso(date: &CalendarDate) -> String {
    date.to_iso()
}

/// 月份标题：`2026年11月`。
pub fn format_month_zh(year: i32, month: u32) -> String {
    format!("{year}年{month}月")
}

/// 月份模式的标题：`2026年`。
pub fn format_year_zh(year: i32) -> String {
    format!("{year}年")
}

/// 日历与按钮的样式。
#[derive(Debug, Clone)]
pub struct CalendarStyle {
    /// 按钮外观；`editable` / `enabled` / `expanded` / `text` 由 [`CalendarBox`] 覆盖。
    pub button: DropDownButtonStyle,

    /// 面板颜色来源（背景、文字、强调色、悬停色）。
    pub theme: Theme,

    /// 辅助窗口的字体 / 缩放设置。
    pub render_settings: RenderSettings,

    /// 一天格子的边长（点）。
    pub cell: f32,

    /// 面板内边距（点）。
    pub padding: f32,

    /// 月份标题行高度（点）。
    pub header_height: f32,

    /// 星期行高度（点）。
    pub weekday_height: f32,

    /// 日期字号（点）。
    pub font_size: f32,

    /// 月份标题字号（点）。
    pub header_size: f32,

    /// 星期行字号（点）。
    pub weekday_size: f32,

    /// 面板文字字体槽。
    pub slot: FontSlot,

    /// 每行从星期几开始。
    pub week_start: Weekday,

    /// 星期行标签，顺序固定为周一…周日。
    pub weekday_labels: [&'static str; 7],

    /// 月份标题格式。
    pub month_format: fn(i32, u32) -> String,

    /// 按钮 / 外部显示的文字格式。
    pub date_format: fn(&CalendarDate) -> String,
}

impl Default for CalendarStyle {
    fn default() -> Self {
        let theme = Theme::default();
        Self {
            button: theme.drop_down_button(),
            theme,
            render_settings: RenderSettings::default(),
            cell: 32.0,
            padding: 10.0,
            header_height: 34.0,
            weekday_height: 22.0,
            font_size: 13.0,
            header_size: 14.0,
            weekday_size: 12.0,
            slot: FontSlot::Candidate,
            week_start: Weekday::Monday,
            weekday_labels: ["一", "二", "三", "四", "五", "六", "日"],
            month_format: format_month_zh,
            date_format: format_date_iso,
        }
    }
}

impl CalendarStyle {
    /// 用主题里的颜色与按钮样式建一份日历样式。
    pub fn from_theme(theme: Theme) -> Self {
        Self {
            button: theme.drop_down_button(),
            theme,
            ..Self::default()
        }
    }

    /// 面板宽度（点）。
    pub fn width(&self) -> f32 {
        self.padding * 2.0 + self.cell * 7.0
    }

    /// 面板高度（点）：标题 + 星期 + 固定 6 行日期。
    pub fn height(&self) -> f32 {
        self.padding * 2.0 + self.header_height + self.weekday_height + self.cell * 6.0
    }

    /// 面板圆角。
    pub fn radius(&self) -> f32 {
        self.theme.radius.min(10.0)
    }
}

/// 与辅助窗口共享的状态。
#[derive(Default)]
struct Shared {
    selected: Option<CalendarDate>,
    pending: Option<CalendarDate>,
    /// 主窗口转发过来的滚轮增量（窗口壳已归一：1.0 = 一格），由辅助窗口消费。
    wheel: f32,
    /// 月份模式：`true` 时辅助窗口显示 3 × 4 的月份网格。
    month_mode: bool,
}

/// 一个可复用的日期选择框。
pub struct CalendarBox {
    name: String,
    selected: Option<CalendarDate>,
    placeholder: String,
    expanded: bool,
    enabled: bool,
    /// 月份模式：展开时辅助窗口按这个状态显示日期网格或月份网格。
    month_mode: bool,
    style: CalendarStyle,
    window: Option<WindowId>,
    shared: Rc<RefCell<Shared>>,
    changed: Option<CalendarDate>,
    button_rect: Option<(i32, i32, i32, i32)>,
    margin: i32,
}

impl CalendarBox {
    /// 建一个日期选择框；`name` 同时是按钮命中区域名与日历区域名的前缀。
    pub fn new(name: impl Into<String>, style: CalendarStyle) -> Self {
        Self {
            name: name.into(),
            selected: None,
            placeholder: String::new(),
            expanded: false,
            enabled: true,
            month_mode: false,
            style,
            window: None,
            shared: Rc::new(RefCell::new(Shared::default())),
            changed: None,
            button_rect: None,
            margin: 0,
        }
    }

    /// 禁用后按钮变灰、不产生命中区域；已展开的日历收起。
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.close_window();
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// 没有选中日期时按钮上显示的文字。
    pub fn set_placeholder(&mut self, text: impl Into<String>) {
        self.placeholder = text.into();
    }

    /// 是否处于月份选择模式；缺省 `false`。
    pub fn month_mode(&self) -> bool {
        self.month_mode
    }

    /// 设置月份模式；展开着的辅助窗口同步切换。
    pub fn set_month_mode(&mut self, month_mode: bool) {
        self.month_mode = month_mode;
        // 共享状态始终跟着属性走：窗口没展开时也要让首次 `sync` 读到新值。
        self.shared.borrow_mut().month_mode = month_mode;
        self.refresh();
    }

    /// 当前选中的日期。
    pub fn selected(&self) -> Option<CalendarDate> {
        self.selected
    }

    /// 外部选中 / 清空日期。
    pub fn set_selected(&mut self, date: Option<CalendarDate>) {
        self.selected = date;
        if self.window.is_some() {
            self.shared.borrow_mut().selected = date;
        }
        self.refresh();
    }

    /// 今天（只读）：始终取系统当前日期，只影响日历里今天外围的圆环。
    pub fn today(&self) -> CalendarDate {
        CalendarDate::today()
    }

    /// 按钮上显示的文字（未选中时是 placeholder）。
    pub fn text(&self) -> String {
        self.selected
            .map(|date| (self.style.date_format)(&date))
            .unwrap_or_else(|| self.placeholder.clone())
    }

    pub fn is_expanded(&self) -> bool {
        self.expanded
    }

    /// 收起日历窗口；不改变 `enabled` / 选中日期。
    pub fn close(&mut self) {
        self.close_window();
    }

    pub fn style(&self) -> &CalendarStyle {
        &self.style
    }

    pub fn style_mut(&mut self) -> &mut CalendarStyle {
        &mut self.style
    }

    /// 把下拉按钮画进 `view`；名字就是 [`CalendarBox::new`] 的 `name`。
    pub fn view(&self, view: &mut View) -> NodeId {
        let mut style = self.style.button.clone();
        style.editable = false;
        style.enabled = self.enabled;
        style.expanded = self.expanded;
        style.text = self.text();
        if !self.enabled {
            style.background = self.style.theme.surface_alt;
            style.text_color = self.style.theme.muted;
            style.chevron_color = self.style.theme.muted;
        }
        view.drop_down_button(self.name.clone(), style)
    }

    /// 每帧调用：取走辅助窗口写回的选择、清理已关闭的窗口。
    pub fn sync(&mut self) {
        self.sync_pending();
    }

    /// 处理主窗口事件：展开 / 收起、跟随移动、Esc / 点回主窗口 / 失焦收起。
    pub fn handle(&mut self, ctx: &Context, event: &AppEvent) {
        self.sync();
        if !self.enabled {
            return;
        }
        match event {
            AppEvent::DropDownButtonChanged { name, expanded } if *name == self.name => {
                if *expanded {
                    self.open(ctx);
                } else {
                    self.close_window();
                }
            }
            AppEvent::Moved => self.on_moved(ctx),
            AppEvent::Resized { .. } if self.window.is_some() => self.on_moved(ctx),
            AppEvent::MouseWheel { delta } if self.window.is_some() && self.cursor_in_popup() => {
                self.shared.borrow_mut().wheel += *delta;
                self.refresh();
            }
            AppEvent::Key { vk, pressed: true }
                if self.window.is_some() && *vk == VK_ESCAPE.0 as u32 =>
            {
                self.close_window();
            }
            AppEvent::MouseButton { pressed: true, .. }
                if self.window.is_some() && !self.cursor_in_button(ctx) =>
            {
                self.close_window();
            }
            AppEvent::Focused(false)
                if self.window.is_some() && !self.foreground_is_owner_or_popup(ctx) =>
            {
                self.close_window()
            }
            _ => {}
        }
    }

    /// 用户选了新日期时返回它（只返回一次）。
    pub fn take_changed(&mut self) -> Option<CalendarDate> {
        self.changed.take()
    }

    fn sync_pending(&mut self) {
        let (pending, month_mode) = {
            let mut shared = self.shared.borrow_mut();
            (shared.pending.take(), shared.month_mode)
        };
        self.month_mode = month_mode;
        if let Some(date) = pending {
            self.selected = Some(date);
            self.changed = Some(date);
            self.close_window();
            return;
        }
        if let Some(window) = self.window
            && !window.is_open()
        {
            self.window = None;
            self.expanded = false;
        }
    }

    fn close_window(&mut self) {
        if let Some(window) = self.window.take() {
            window.close();
        }
        self.expanded = false;
    }

    fn refresh(&self) {
        if let Some(window) = self.window {
            window.request_redraw();
        }
    }

    fn on_moved(&mut self, ctx: &Context) {
        if self.window.is_none() {
            return;
        }
        let Some(rect) = ctx.region_screen_rect(&self.name) else {
            return;
        };
        self.button_rect = Some(rect);
        self.place(ctx);
    }

    fn foreground_is_owner_or_popup(&self, ctx: &Context) -> bool {
        let Some(window) = self.window else {
            return false;
        };
        let owner = ctx.hwnd();
        let popup = HWND(window.raw() as *mut _);
        let foreground = unsafe { GetForegroundWindow() };
        foreground == owner || foreground == popup
    }

    fn cursor_in_button(&self, ctx: &Context) -> bool {
        let Some(rect) = ctx.region_screen_rect(&self.name) else {
            return false;
        };
        let mut point = POINT::default();
        if unsafe { GetCursorPos(&mut point) }.is_err() {
            return false;
        }
        point.x >= rect.0
            && point.x < rect.0 + rect.2
            && point.y >= rect.1
            && point.y < rect.1 + rect.3
    }

    fn cursor_in_popup(&self) -> bool {
        let Some(window) = self.window else {
            return false;
        };
        let mut rect = RECT::default();
        if unsafe { GetWindowRect(HWND(window.raw() as *mut _), &mut rect) }.is_err() {
            return false;
        }
        let mut point = POINT::default();
        if unsafe { GetCursorPos(&mut point) }.is_err() {
            return false;
        }
        point.x >= rect.left && point.x < rect.right && point.y >= rect.top && point.y < rect.bottom
    }

    fn open(&mut self, ctx: &Context) {
        if self.window.is_some() || !self.enabled {
            return;
        }
        let Some(rect) = ctx.region_screen_rect(&self.name) else {
            return;
        };
        let anchor = self.selected.unwrap_or_else(CalendarDate::today);
        {
            let mut shared = self.shared.borrow_mut();
            shared.selected = self.selected;
            shared.pending = None;
            shared.wheel = 0.0;
            shared.month_mode = self.month_mode;
        }
        let popup = CalendarPopup {
            name: self.name.clone(),
            owner: ctx.hwnd(),
            shared: Rc::clone(&self.shared),
            style: self.style.clone(),
            year: anchor.year,
            month: anchor.month,
            month_mode: self.month_mode,
            pointer: None,
            wheel_accum: 0.0,
        };
        let options = WindowOptions {
            title: self.name.clone(),
            size: (self.style.width(), self.style.height()),
            minimum_width: None,
            minimum_height: None,
            allow_resize: false,
            top_most: true,
            no_activate: true,
            movable: false,
            shadow: true,
            corner_radius: 8.0,
            render_settings: self.style.render_settings.clone(),
            ..WindowOptions::default()
        };
        let Some(window) = ctx.open_window(options, popup) else {
            return;
        };
        self.window = Some(window);
        self.expanded = true;
        // 用辅助窗口自己的阴影留白，而不是 owner 的：owner 可能是系统边框主窗口。
        self.margin = window
            .shadow_margin()
            .unwrap_or_else(|| ctx.shadow_margin());
        self.button_rect = Some(rect);
        self.place(ctx);
    }

    /// 把日历窗口放到按钮正下方，右侧与按钮右侧对齐；宽度至少为
    /// `CalendarStyle::width()`（当前 demo 的辅助窗口宽度）。下方放不下就翻到上方，
    /// 再不行夹进工作区。
    fn place(&self, ctx: &Context) {
        let (Some(window), Some(rect)) = (self.window, self.button_rect) else {
            return;
        };
        let scale = ctx.dpi() as f32 / 96.0;
        let margin = self.margin;
        let work = monitor::work_area_near(POINT {
            x: rect.0,
            y: rect.1,
        });
        let hwnd = HWND(window.raw() as *mut _);
        let mut actual = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut actual) }.is_err() {
            return;
        }
        let window_width = actual.right - actual.left;
        let window_height = actual.bottom - actual.top;
        let content_width = (window_width - margin * 2).max(1);
        let content_height = (window_height - margin * 2).max(1);
        let gap = (8.0 * scale).round() as i32;

        let below = rect.1 + rect.3 + gap - margin;
        let above = rect.1 - content_height - gap - margin;
        let y = if below + window_height <= work.bottom {
            below
        } else if above >= work.top {
            above
        } else {
            (work.bottom - window_height).max(work.top)
        };
        // 内容区右侧 = 按钮右侧；窗口外框再减掉窗口自己的阴影留白。
        let x = rect.0 + rect.2 - content_width - margin;

        unsafe {
            let _ = SetWindowPos(
                hwnd,
                None,
                x,
                y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
}

/// 日历面板的绘制数据；`View::self_drawing_panel` 的闭包按值捕获它。
#[derive(Debug, Clone)]
struct CalendarFace {
    name: String,
    year: i32,
    month: u32,
    month_mode: bool,
    selected: Option<CalendarDate>,
    today: CalendarDate,
    style: CalendarStyle,
}

/// 日历辅助窗口里的应用。
struct CalendarPopup {
    name: String,
    owner: HWND,
    shared: Rc<RefCell<Shared>>,
    style: CalendarStyle,
    year: i32,
    month: u32,
    month_mode: bool,
    pointer: Option<(f32, f32)>,
    wheel_accum: f32,
}

impl CalendarPopup {
    /// 前后移动一格：日期模式换月，月份模式换年。
    fn shift(&mut self, steps: i32) {
        if self.month_mode {
            self.year += steps;
        } else {
            let (year, month) = shift_month(self.year, self.month, steps);
            self.year = year;
            self.month = month;
        }
    }

    fn set_month_mode(&mut self, month_mode: bool) {
        self.month_mode = month_mode;
        self.shared.borrow_mut().month_mode = month_mode;
        // 让主窗口也重画一帧，外部状态（例如模式标签）才能跟上。
        unsafe {
            let _ = InvalidateRect(Some(self.owner), None, false);
        }
    }

    fn apply_wheel(&mut self, delta: f32) {
        // 窗口壳已经把原始 120 归一成“一格 = 1.0”，这里按格累计。
        self.wheel_accum += delta;
        let steps = self.wheel_accum.trunc() as i32;
        if steps == 0 {
            return;
        }
        self.wheel_accum -= steps as f32;
        // 滚轮向上 = 上一格：日期模式上一月，月份模式上一年。
        self.shift(-steps);
    }

    fn close(&self, ctx: &Context) {
        unsafe {
            let _ = InvalidateRect(Some(self.owner), None, false);
        }
        ctx.close();
    }

    /// 处理面板动作，返回需要选中的日期（只有日期格会选中并关闭窗口）。
    fn on_action(&mut self, action: &str) -> Option<CalendarDate> {
        let suffix = action.strip_prefix(&format!("{}/", self.name))?;
        match suffix {
            "prev" => self.shift(-1),
            "next" => self.shift(1),
            "title" => self.set_month_mode(!self.month_mode),
            _ => {
                if let Some(month) = suffix
                    .strip_prefix("month/")
                    .and_then(|value| value.parse::<u32>().ok())
                    && (1..=12).contains(&month)
                {
                    self.month = month;
                    self.set_month_mode(false);
                    return None;
                }
                return suffix.strip_prefix("day/").and_then(CalendarDate::from_iso);
            }
        }
        None
    }

    /// 处理 `name/prev` / `name/next` / `name/title` / `name/month/N` / `name/day/YYYY-MM-DD`。
    fn apply_action(&mut self, ctx: &Context, action: &str) {
        if let Some(date) = self.on_action(action) {
            self.shared.borrow_mut().pending = Some(date);
            self.close(ctx);
        }
    }
}

impl Application for CalendarPopup {
    fn update(&mut self, ctx: &mut Context) {
        let (wheel, month_mode) = {
            let mut shared = self.shared.borrow_mut();
            (std::mem::take(&mut shared.wheel), shared.month_mode)
        };
        // 主窗口的 `set_month_mode` 也通过共享状态传下来。
        self.month_mode = month_mode;
        self.apply_wheel(wheel);
        for event in ctx.events() {
            match event {
                AppEvent::RegionClicked(action) => self.apply_action(ctx, action),
                AppEvent::Key { vk, pressed: true } if *vk == VK_ESCAPE.0 as u32 => self.close(ctx),
                AppEvent::MouseWheel { delta } => self.apply_wheel(*delta),
                AppEvent::MouseMoved { x, y } => self.pointer = Some((*x, *y)),
                AppEvent::MouseLeft => self.pointer = None,
                _ => {}
            }
        }
    }

    fn view(&mut self, ctx: &Context) -> cloud_ui_render::Document {
        let (width, height) = ctx.size();
        let mut view = View::new(width, height);
        if let Some((x, y)) = self.pointer {
            view.pointer(x, y);
        }
        let shared = self.shared.borrow();
        let face = CalendarFace {
            name: self.name.clone(),
            year: self.year,
            month: self.month,
            month_mode: self.month_mode,
            selected: shared.selected,
            today: CalendarDate::today(),
            style: self.style.clone(),
        };
        let style = SelfDrawingPanelStyle::filled(self.style.theme.surface, self.style.radius());
        view.self_drawing_panel(self.name.clone(), style, move |panel| {
            draw_calendar(panel, &face);
        });
        view.build_with_shaper(ctx)
    }
}

/// 月份前后移动；返回新的 `(年, 月)`。
fn shift_month(year: i32, month: u32, delta: i32) -> (i32, u32) {
    let total = year * 12 + month as i32 - 1 + delta;
    (total.div_euclid(12), (total.rem_euclid(12) + 1) as u32)
}

/// 在自绘面板里画整个日历。
fn draw_calendar(panel: &mut SelfDrawingPanelContext<'_>, face: &CalendarFace) {
    let style = &face.style;
    let theme = style.theme;
    let pad = style.padding;
    let cell = style.cell;
    let grid_width = cell * 7.0;
    let header = Rect::new(pad, pad, grid_width, style.header_height);
    let prev = Rect::new(header.x, header.y, cell, header.height);
    let next = Rect::new(header.right() - cell, header.y, cell, header.height);
    let title = Rect::new(
        header.x + cell,
        header.y,
        (grid_width - cell * 2.0).max(0.0),
        header.height,
    );

    let hover_radius = (cell * 0.5 - 2.0).max(0.0);
    for (rect, right) in [(prev, false), (next, true)] {
        if panel.contains(rect) {
            panel.circle(
                rect.x + cell * 0.5,
                rect.y + rect.height * 0.5,
                hover_radius,
                theme.surface_alt,
            );
        }
        draw_arrow(panel, rect, right, theme.muted);
    }
    if panel.contains(title) {
        panel.rect(title, 8.0, theme.surface_alt);
    }
    let header_text = if face.month_mode {
        format_year_zh(face.year)
    } else {
        (style.month_format)(face.year, face.month)
    };
    panel.text_centered(
        header_text,
        title,
        SelfDrawingPanelText {
            size: style.header_size,
            slot: style.slot,
            color: theme.text,
        },
    );
    panel.region(format!("{}/prev", face.name), prev);
    panel.region(format!("{}/next", face.name), next);
    panel.region(format!("{}/title", face.name), title);

    if face.month_mode {
        draw_months(panel, face, grid_width);
        return;
    }

    let weekday_top = pad + style.header_height;
    for column in 0..7 {
        let rect = Rect::new(
            pad + column as f32 * cell,
            weekday_top,
            cell,
            style.weekday_height,
        );
        let index = (style.week_start.index() + column) % 7;
        panel.text_centered(
            style.weekday_labels[index],
            rect,
            SelfDrawingPanelText {
                size: style.weekday_size,
                slot: style.slot,
                color: theme.muted,
            },
        );
    }

    let first = CalendarDate {
        year: face.year,
        month: face.month,
        day: 1,
    };
    let offset = (first.weekday().index() + 7 - style.week_start.index()) % 7;
    let start = first.add_days(-(offset as i64));
    let grid_top = weekday_top + style.weekday_height;
    let text = SelfDrawingPanelText {
        size: style.font_size,
        slot: style.slot,
        color: theme.text,
    };
    let muted = SelfDrawingPanelText {
        size: style.font_size,
        slot: style.slot,
        color: Color::rgba(theme.muted.r, theme.muted.g, theme.muted.b, 130),
    };
    let selected = SelfDrawingPanelText {
        size: style.font_size,
        slot: style.slot,
        color: theme.accent_text,
    };

    for row in 0..6 {
        for column in 0..7 {
            let date = start.add_days(i64::from(row * 7 + column));
            let rect = Rect::new(
                pad + column as f32 * cell,
                grid_top + row as f32 * cell,
                cell,
                cell,
            );
            let in_month = date.year == face.year && date.month == face.month;
            if face.selected == Some(date) {
                panel.circle(
                    rect.x + cell * 0.5,
                    rect.y + cell * 0.5,
                    (cell * 0.5 - 2.0).max(0.0),
                    theme.accent,
                );
                panel.text_centered(date.day.to_string(), rect, selected);
            } else {
                let hovered = panel.contains(rect);
                if hovered {
                    panel.rect(rect, (cell * 0.5 - 2.0).max(0.0), theme.surface_alt);
                }
                if date == face.today {
                    // 今天：与选中日期同尺寸的圆环，边框 2 物理像素，不填充。
                    let radius = (cell * 0.5 - 2.0).max(0.0);
                    let stroke = 2.0 / panel.scale();
                    let inner = (radius - stroke).max(0.0);
                    let cx = rect.x + cell * 0.5;
                    let cy = rect.y + cell * 0.5;
                    panel.circle(cx, cy, radius, theme.accent);
                    panel.circle(
                        cx,
                        cy,
                        inner,
                        if hovered {
                            theme.surface_alt
                        } else {
                            theme.surface
                        },
                    );
                }
                panel.text_centered(
                    date.day.to_string(),
                    rect,
                    if in_month { text } else { muted },
                );
            }
            panel.region(format!("{}/day/{}", face.name, date.to_iso()), rect);
        }
    }
}

/// 月份名称；月份模式下按 3 列 × 4 行显示。
const MONTH_LABELS: [&str; 12] = [
    "一月",
    "二月",
    "三月",
    "四月",
    "五月",
    "六月",
    "七月",
    "八月",
    "九月",
    "十月",
    "十一月",
    "十二月",
];

/// 月份模式：月份网格占满日期网格与星期行的位置，当前月份用强调色块标出。
fn draw_months(panel: &mut SelfDrawingPanelContext<'_>, face: &CalendarFace, grid_width: f32) {
    let style = &face.style;
    let theme = style.theme;
    let top = style.padding + style.header_height;
    let height = style.weekday_height + style.cell * 6.0;
    let cell_width = grid_width / 3.0;
    let cell_height = height / 4.0;
    for (index, label) in MONTH_LABELS.iter().enumerate() {
        let row = index / 3;
        let column = index % 3;
        let rect = Rect::new(
            style.padding + column as f32 * cell_width,
            top + row as f32 * cell_height,
            cell_width,
            cell_height,
        );
        let highlight = Rect::new(
            rect.x + 6.0,
            rect.y + 4.0,
            (rect.width - 12.0).max(0.0),
            (rect.height - 8.0).max(0.0),
        );
        let current = face.month == index as u32 + 1;
        if current {
            panel.rect(highlight, 8.0, theme.accent);
        } else if panel.contains(rect) {
            panel.rect(highlight, 8.0, theme.surface_alt);
        }
        panel.text_centered(
            *label,
            rect,
            SelfDrawingPanelText {
                size: style.font_size,
                slot: style.slot,
                color: if current {
                    theme.accent_text
                } else {
                    theme.text
                },
            },
        );
        panel.region(format!("{}/month/{}", face.name, index + 1), rect);
    }
}

/// 画一个「‹ / ›」箭头：两条等长的 1 物理像素线，端点在水平中线上相接。
fn draw_arrow(panel: &mut SelfDrawingPanelContext<'_>, rect: Rect, right: bool, color: Color) {
    let cx = rect.x + rect.width * 0.5;
    let cy = rect.y + rect.height * 0.5;
    let half = 4.0;
    let thickness = 1.0 / panel.scale();
    let direction = if right { 1.0 } else { -1.0 };
    let tip = (cx + direction * half * 0.5, cy);
    panel.line(
        tip,
        (cx - direction * half * 0.5, cy - half),
        thickness,
        color,
    );
    panel.line(
        tip,
        (cx - direction * half * 0.5, cy + half),
        thickness,
        color,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measure(text: &str, _slot: FontSlot, size: f32) -> (f32, f32) {
        (text.chars().count() as f32 * size * 0.6, size * 1.25)
    }

    #[test]
    fn known_dates_map_to_the_right_weekday() {
        assert_eq!(
            CalendarDate::new(1970, 1, 1).unwrap().weekday(),
            Weekday::Thursday
        );
        assert_eq!(
            CalendarDate::new(2000, 1, 1).unwrap().weekday(),
            Weekday::Saturday
        );
        assert_eq!(
            CalendarDate::new(2024, 2, 29).unwrap().weekday(),
            Weekday::Thursday
        );
        assert_eq!(
            CalendarDate::new(2026, 11, 30).unwrap().weekday(),
            Weekday::Monday
        );
    }

    #[test]
    fn dates_round_trip_and_reject_invalid_days() {
        let date = CalendarDate::new(2026, 11, 30).unwrap();
        assert_eq!(date.to_iso(), "2026-11-30");
        assert_eq!(CalendarDate::from_iso("2026-11-30"), Some(date));
        assert_eq!(CalendarDate::from_iso("2026-02-29"), None);
        assert_eq!(CalendarDate::from_iso("2024-02-30"), None);
        assert_eq!(CalendarDate::from_iso("2026-11"), None);
        assert_eq!(
            CalendarDate::new(2024, 2, 29),
            Some(CalendarDate {
                year: 2024,
                month: 2,
                day: 29,
            })
        );
    }

    #[test]
    fn adding_months_clamps_to_the_end_of_the_month() {
        let january = CalendarDate::new(2024, 1, 31).unwrap();
        assert_eq!(
            january.add_months(1),
            CalendarDate::new(2024, 2, 29).unwrap()
        );
        let december = CalendarDate::new(2026, 12, 15).unwrap();
        assert_eq!(
            december.add_months(1),
            CalendarDate::new(2027, 1, 15).unwrap()
        );
        assert_eq!(shift_month(2026, 1, -1), (2025, 12));
        assert_eq!(shift_month(2026, 12, 1), (2027, 1));
    }

    #[test]
    fn the_button_shows_the_selected_date() {
        let mut calendar = CalendarBox::new("date", CalendarStyle::default());
        calendar.set_placeholder("请选择");
        assert_eq!(calendar.text(), "请选择");
        calendar.set_selected(CalendarDate::new(2026, 11, 30));
        assert_eq!(calendar.text(), "2026-11-30");

        let mut view = View::new(300.0, 80.0);
        calendar.view(&mut view);
        let document = view.build(measure);
        assert_eq!(document.regions[0].name, "date");
        assert_eq!(
            document.regions[0].handlers,
            [("drop_down_toggle".to_owned(), "false".to_owned())]
        );
        assert!(document.elements.iter().any(|element| matches!(
            element,
            cloud_ui_render::Element::Text { text, .. } if text == "2026-11-30"
        )));
    }

    #[test]
    fn a_disabled_calendar_has_no_hit_region() {
        let mut calendar = CalendarBox::new("date", CalendarStyle::default());
        calendar.set_enabled(false);
        let mut view = View::new(300.0, 80.0);
        calendar.view(&mut view);
        let document = view.build(measure);
        assert!(document.regions.is_empty());
    }

    #[test]
    fn the_button_stays_non_editable_even_if_the_style_asks() {
        let mut style = CalendarStyle::default();
        style.button.editable = true;
        let calendar = CalendarBox::new("date", style);
        let mut view = View::new(300.0, 80.0);
        calendar.view(&mut view);
        let document = view.build(measure);
        assert_eq!(document.regions.len(), 1);
        assert_eq!(document.regions[0].name, "date");
        assert_eq!(
            document.regions[0].handlers,
            [("drop_down_toggle".to_owned(), "false".to_owned())]
        );
    }

    #[test]
    fn a_pending_date_becomes_the_new_selection() {
        let mut calendar = CalendarBox::new("date", CalendarStyle::default());
        let date = CalendarDate::new(2026, 11, 30).unwrap();
        calendar.shared.borrow_mut().pending = Some(date);
        calendar.sync();
        assert_eq!(calendar.selected(), Some(date));
        assert_eq!(calendar.take_changed(), Some(date));
        assert_eq!(calendar.take_changed(), None);
    }

    #[test]
    fn today_draws_a_two_pixel_ring_around_the_day() {
        let style = CalendarStyle::default();
        let face = CalendarFace {
            name: "date".to_owned(),
            year: 2026,
            month: 11,
            month_mode: false,
            selected: CalendarDate::new(2026, 11, 15),
            today: CalendarDate::new(2026, 11, 30).unwrap(),
            style: style.clone(),
        };
        let mut view = View::new(style.width(), style.height());
        view.set_dpi(96);
        view.self_drawing_panel(
            "date",
            SelfDrawingPanelStyle::filled(style.theme.surface, style.radius()),
            move |panel| draw_calendar(panel, &face),
        );
        let document = view.build(measure);
        let panel = document
            .elements
            .iter()
            .find_map(|element| match element {
                cloud_ui_render::Element::SelfDrawingPanel(panel) => Some(panel),
                _ => None,
            })
            .expect("panel");
        let circles: Vec<(f32, f32, f32, Color)> = panel
            .children
            .iter()
            .filter_map(|element| match element {
                cloud_ui_render::Element::Circle {
                    cx,
                    cy,
                    radius,
                    color,
                } => Some((*cx, *cy, *radius, *color)),
                _ => None,
            })
            .collect();
        // 11 月 30 日：第 6 行第 1 列；外圈强调色，内圈底板色，边框 2 物理像素。
        assert!(circles.contains(&(26.0, 242.0, 14.0, style.theme.accent)));
        assert!(circles.contains(&(26.0, 242.0, 12.0, style.theme.surface)));
        // 选中的 11 月 15 日仍然是一块实心圆。
        assert!(circles.contains(&(218.0, 146.0, 14.0, style.theme.accent)));
    }

    #[test]
    fn wheel_steps_move_one_month_per_notch() {
        let mut popup = CalendarPopup {
            name: "date".to_owned(),
            owner: HWND(std::ptr::null_mut()),
            shared: Rc::new(RefCell::new(Shared::default())),
            style: CalendarStyle::default(),
            year: 2026,
            month: 11,
            month_mode: false,
            pointer: None,
            wheel_accum: 0.0,
        };
        popup.apply_wheel(1.0);
        assert_eq!((popup.year, popup.month), (2026, 10));
        popup.apply_wheel(-1.0);
        assert_eq!((popup.year, popup.month), (2026, 11));
        popup.apply_wheel(0.5);
        assert_eq!((popup.year, popup.month), (2026, 11));
        popup.apply_wheel(0.5);
        assert_eq!((popup.year, popup.month), (2026, 10));
    }

    #[test]
    fn month_mode_defaults_to_false_and_can_be_set() {
        let mut calendar = CalendarBox::new("date", CalendarStyle::default());
        assert!(!calendar.month_mode());
        calendar.set_month_mode(true);
        assert!(calendar.month_mode());
        // 没有窗口时 sync 不能把初始属性冲掉。
        calendar.sync();
        assert!(calendar.month_mode());
    }

    #[test]
    fn clicking_the_title_toggles_month_mode_and_a_month_returns_to_dates() {
        let mut popup = CalendarPopup {
            name: "date".to_owned(),
            owner: HWND(std::ptr::null_mut()),
            shared: Rc::new(RefCell::new(Shared::default())),
            style: CalendarStyle::default(),
            year: 2026,
            month: 11,
            month_mode: false,
            pointer: None,
            wheel_accum: 0.0,
        };
        popup.on_action("date/title");
        assert!(popup.month_mode);
        assert!(popup.shared.borrow().month_mode);

        popup.on_action("date/month/5");
        assert!(!popup.month_mode);
        assert!(!popup.shared.borrow().month_mode);
        assert_eq!((popup.year, popup.month), (2026, 5));
    }

    #[test]
    fn month_mode_changes_years_by_wheel_or_arrow() {
        let mut popup = CalendarPopup {
            name: "date".to_owned(),
            owner: HWND(std::ptr::null_mut()),
            shared: Rc::new(RefCell::new(Shared::default())),
            style: CalendarStyle::default(),
            year: 2026,
            month: 11,
            month_mode: true,
            pointer: None,
            wheel_accum: 0.0,
        };
        popup.apply_wheel(1.0);
        assert_eq!((popup.year, popup.month), (2025, 11));
        popup.apply_wheel(-1.0);
        assert_eq!((popup.year, popup.month), (2026, 11));
        popup.on_action("date/prev");
        assert_eq!((popup.year, popup.month), (2025, 11));
        popup.on_action("date/next");
        assert_eq!((popup.year, popup.month), (2026, 11));

        popup.month_mode = false;
        popup.on_action("date/next");
        assert_eq!((popup.year, popup.month), (2026, 12));
    }

    #[test]
    fn month_mode_draws_twelve_month_regions_and_the_year_title() {
        let style = CalendarStyle::default();
        let face = CalendarFace {
            name: "date".to_owned(),
            year: 2026,
            month: 11,
            month_mode: true,
            selected: CalendarDate::new(2026, 11, 15),
            today: CalendarDate::new(2026, 11, 30).unwrap(),
            style: style.clone(),
        };
        let mut view = View::new(style.width(), style.height());
        view.self_drawing_panel(
            "date",
            SelfDrawingPanelStyle::filled(style.theme.surface, style.radius()),
            move |panel| draw_calendar(panel, &face),
        );
        let document = view.build(measure);
        let names: Vec<&str> = document
            .regions
            .iter()
            .map(|region| region.name.as_str())
            .collect();
        assert!(names.contains(&"date/title"));
        for month in 1..=12 {
            let region = format!("date/month/{month}");
            assert!(names.contains(&region.as_str()));
        }
        assert_eq!(
            names
                .iter()
                .filter(|name| name.starts_with("date/month/"))
                .count(),
            12
        );
        assert!(!names.iter().any(|name| name.starts_with("date/day/")));

        let panel = document
            .elements
            .iter()
            .find_map(|element| match element {
                cloud_ui_render::Element::SelfDrawingPanel(panel) => Some(panel),
                _ => None,
            })
            .expect("panel");
        assert!(panel.children.iter().any(|element| matches!(
            element,
            cloud_ui_render::Element::Text { text, .. } if text == "2026年"
        )));
        assert!(panel.children.iter().any(|element| matches!(
            element,
            cloud_ui_render::Element::Text { text, .. } if text == "十一月"
        )));
    }

    #[test]
    fn hovering_a_month_arrow_draws_the_selection_sized_circle() {
        let style = CalendarStyle::default();
        let face = CalendarFace {
            name: "date".to_owned(),
            year: 2026,
            month: 11,
            month_mode: false,
            selected: CalendarDate::new(2026, 11, 15),
            today: CalendarDate::new(2026, 11, 30).unwrap(),
            style: style.clone(),
        };
        let mut view = View::new(style.width(), style.height());
        view.set_dpi(96);
        view.pointer(26.0, 27.0);
        view.self_drawing_panel(
            "date",
            SelfDrawingPanelStyle::filled(style.theme.surface, style.radius()),
            move |panel| draw_calendar(panel, &face),
        );
        let document = view.build(measure);
        let panel = document
            .elements
            .iter()
            .find_map(|element| match element {
                cloud_ui_render::Element::SelfDrawingPanel(panel) => Some(panel),
                _ => None,
            })
            .expect("panel");
        assert!(panel.children.iter().any(|element| matches!(
            element,
            cloud_ui_render::Element::Circle { cx, cy, radius, color }
                if (*cx - 26.0).abs() < 0.01
                    && (*cy - 27.0).abs() < 0.01
                    && (*radius - 14.0).abs() < 0.01
                    && *color == style.theme.surface_alt
        )));
    }

    #[test]
    fn the_panel_draws_weekdays_and_day_regions() {
        let style = CalendarStyle::default();
        let face = CalendarFace {
            name: "date".to_owned(),
            year: 2026,
            month: 11,
            month_mode: false,
            selected: CalendarDate::new(2026, 11, 30),
            today: CalendarDate::new(2026, 11, 30).unwrap(),
            style: style.clone(),
        };
        let mut view = View::new(style.width(), style.height());
        view.self_drawing_panel(
            "date",
            SelfDrawingPanelStyle::filled(style.theme.surface, style.radius()),
            move |panel| draw_calendar(panel, &face),
        );
        let document = view.build(measure);
        let names: Vec<&str> = document
            .regions
            .iter()
            .map(|region| region.name.as_str())
            .collect();
        assert!(names.contains(&"date/prev"));
        assert!(names.contains(&"date/next"));
        assert!(names.contains(&"date/day/2026-11-30"));
        assert!(names.contains(&"date/day/2026-10-26"));
        assert_eq!(
            names
                .iter()
                .filter(|name| name.starts_with("date/day/"))
                .count(),
            42
        );
        assert!(document.elements.iter().any(|element| matches!(
            element,
            cloud_ui_render::Element::SelfDrawingPanel(panel) if panel.clip
        )));
    }
}
