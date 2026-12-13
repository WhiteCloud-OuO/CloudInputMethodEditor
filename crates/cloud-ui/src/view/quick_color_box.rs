//! QuickColorBox：下拉式颜色选择复合控件 + 其内置调色辅助窗口。
//!
//! 按钮显示大写颜色值：`use_opacity == false` 是 `#RRGGBB`，`true` 是 `#AARRGGBB`。
//! 辅助窗口左上角是 HSV 色盘，右上角是实时颜色预览（自绘面板，带透明栅格），右下角是 RGB(A) 滑轨与
//! 0-255 整数编辑框；只有 `use_opacity == true` 时出现 alpha 行。

use std::cell::{Cell, RefCell};
use std::f32::consts::TAU;
use std::rc::Rc;

use cloud_ui_render::{Color, Document, Element, checkerboard_pixmap, hsv_wheel_pixmap};

use crate::{
    Align, AppEvent, Application, Context, Edges, MouseButton, NodeId, Rect,
    SelfDrawingPanelContext, SelfDrawingPanelStyle, SelfDrawingPanelText, StackStyle,
    TextEditField, TextEditStyle, TextType, Theme, View, WindowId, WindowOptions,
};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetForegroundWindow, GetWindowThreadProcessId, SWP_NOACTIVATE, SWP_NOSIZE,
    SWP_NOZORDER, SetWindowPos, ShowCursor,
};

const BUTTON_WIDTH: f32 = 162.0;
/// 主按钮左边实色预览框的边长 / 圆角 / 与按钮的间距（点）。
const SWATCH_SIZE: f32 = 30.0;
const SWATCH_RADIUS: f32 = 8.0;
const SWATCH_GAP: f32 = 8.0;
/// 预览框黑边的物理像素宽度。
const SWATCH_BORDER_PX: f32 = 1.0;
/// 辅助窗口与按钮之间的垂直间隔（物理像素）。
const POPUP_GAP: i32 = 8;
const POPUP_PADDING: f32 = 12.0;
const POPUP_GAP_X: f32 = 12.0;
const WHEEL_PANEL: f32 = 170.0;
const WHEEL_SIZE: f32 = 160.0;
const PREVIEW_WIDTH: f32 = 260.0;
const PREVIEW_HEIGHT: f32 = 34.0;
const PREVIEW_RADIUS: f32 = 10.0;
/// 透明度栅格的格子边长（点）。
const CHECKER_CELL: f32 = 8.0;
/// 预览面板与第一条滑轨之间的距离（像素）。
const PREVIEW_GAP: f32 = 10.0;
/// 顶部一行的高度：左色盘与右侧「预览 + 滑轨」列取较高者。
const TOP_ROW_HEIGHT: f32 = WHEEL_PANEL;
const SLIDER_ROW_HEIGHT: f32 = 34.0;
const SLIDER_ROW_GAP: f32 = 8.0;
/// 滑轨宽度（物理像素）。
const SLIDER_WIDTH: f32 = 130.0;
/// 数字框宽度（点）；单行 RichEdit 左右各留半个行高，实际文字区约为这里减 34。
const EDIT_WIDTH: f32 = 96.0;
const CHANNEL_GAP: f32 = 8.0;

/// 一个 RGBA 颜色；十六进制输出统一大写。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// 按钮 / 状态文字：`#AARRGGBB` 或 `#RRGGBB`，强制大写。
    pub fn hex(self, use_opacity: bool) -> String {
        if use_opacity {
            format!("#{:02X}{:02X}{:02X}{:02X}", self.a, self.r, self.g, self.b)
        } else {
            format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
        }
    }

    /// 解析 `#RRGGBB` / `#AARRGGBB`（也接受不带 `#`、大小写混合）。
    pub fn from_hex(text: &str) -> Option<Self> {
        let hex = text.trim().trim_start_matches('#');
        let digits = u32::from_str_radix(hex, 16).ok()?;
        match hex.len() {
            8 => Some(Self::new(
                (digits >> 16) as u8,
                (digits >> 8) as u8,
                digits as u8,
                (digits >> 24) as u8,
            )),
            6 => Some(Self::new(
                (digits >> 16) as u8,
                (digits >> 8) as u8,
                digits as u8,
                0xFF,
            )),
            _ => None,
        }
    }

    fn color(self) -> Color {
        Color::rgba(self.r, self.g, self.b, self.a)
    }

    fn channel(self, channel: Channel) -> u8 {
        match channel {
            Channel::Red => self.r,
            Channel::Green => self.g,
            Channel::Blue => self.b,
            Channel::Alpha => self.a,
        }
    }

    fn set_channel(&mut self, channel: Channel, value: u8) {
        match channel {
            Channel::Red => self.r = value,
            Channel::Green => self.g = value,
            Channel::Blue => self.b = value,
            Channel::Alpha => self.a = value,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Channel {
    Red,
    Green,
    Blue,
    Alpha,
}

impl Channel {
    const ALL: [Self; 4] = [Self::Red, Self::Green, Self::Blue, Self::Alpha];

    const fn index(self) -> usize {
        match self {
            Self::Red => 0,
            Self::Green => 1,
            Self::Blue => 2,
            Self::Alpha => 3,
        }
    }

    const fn suffix(self) -> &'static str {
        match self {
            Self::Red => "r",
            Self::Green => "g",
            Self::Blue => "b",
            Self::Alpha => "a",
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::Red => "R",
            Self::Green => "G",
            Self::Blue => "B",
            Self::Alpha => "A",
        }
    }

    fn from_suffix(text: &str) -> Option<Self> {
        match text {
            "r" => Some(Self::Red),
            "g" => Some(Self::Green),
            "b" => Some(Self::Blue),
            "a" => Some(Self::Alpha),
            _ => None,
        }
    }
}

/// 辅助窗口里的通道控件名：`名字/kind/通道后缀`。
fn channel_of(name: &str, root: &str, kind: &str) -> Option<Channel> {
    Channel::from_suffix(name.strip_prefix(&format!("{root}/{kind}/"))?)
}

fn slider_rows(use_opacity: bool) -> usize {
    if use_opacity { 4 } else { 3 }
}

/// 弹出面板坐标 → 色盘上的 (色相, 饱和度)；圆外返回 `None`。
///
/// 手柄绘制和这里必须用同一个半径比例，点在手柄上才不会越点越往中心漂。
fn wheel_pick(x: f32, y: f32) -> Option<(f32, f32)> {
    let center = POPUP_PADDING + WHEEL_PANEL * 0.5;
    let radius = WHEEL_SIZE * 0.5;
    let dx = x - center;
    let dy = y - center;
    let distance = (dx * dx + dy * dy).sqrt();
    if distance > radius {
        return None;
    }
    let hue = dy.atan2(dx).rem_euclid(TAU) / TAU;
    Some((hue, (distance / radius).clamp(0.0, 1.0)))
}

fn slider_column_height(use_opacity: bool) -> f32 {
    let rows = slider_rows(use_opacity) as f32;
    rows * SLIDER_ROW_HEIGHT + (rows - 1.0) * SLIDER_ROW_GAP
}

fn right_column_height(use_opacity: bool) -> f32 {
    PREVIEW_HEIGHT + PREVIEW_GAP + slider_column_height(use_opacity)
}

fn popup_width() -> f32 {
    POPUP_PADDING * 2.0 + WHEEL_PANEL + POPUP_GAP_X + PREVIEW_WIDTH
}

fn popup_height(use_opacity: bool) -> f32 {
    POPUP_PADDING * 2.0 + right_column_height(use_opacity).max(TOP_ROW_HEIGHT)
}

/// 下拉式颜色选择框。
pub struct QuickColorBox {
    name: String,
    color: Rc<RefCell<Rgba>>,
    use_opacity: bool,
    open: Rc<Cell<bool>>,
    /// 用户是否通过辅助窗口改过颜色；`AppLayout` 用它决定何时发事件。
    changed: Rc<Cell<bool>>,
    expanded: bool,
    window: Option<WindowId>,
    margin: i32,
}

impl QuickColorBox {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            color: Rc::new(RefCell::new(Rgba::new(0x33, 0xCC, 0xFF, 0xFF))),
            use_opacity: false,
            open: Rc::new(Cell::new(false)),
            changed: Rc::new(Cell::new(false)),
            expanded: false,
            window: None,
            margin: 0,
        }
    }

    /// 按钮显示 ARGB（`true`）还是 RGB（`false`）。
    pub fn use_opacity(&self) -> bool {
        self.use_opacity
    }

    /// 切换透明度显示；已经打开的辅助窗口会收起，下次按新布局展开。
    pub fn set_use_opacity(&mut self, use_opacity: bool) {
        if self.use_opacity == use_opacity {
            return;
        }
        self.use_opacity = use_opacity;
        self.close();
    }

    pub fn summary(&self) -> String {
        self.color.borrow().hex(self.use_opacity)
    }

    /// 外部设置颜色；打开着的辅助窗口共享同一份颜色状态，会直接跟着变。
    pub fn set_color(&mut self, color: Rgba) {
        *self.color.borrow_mut() = color;
    }

    /// 当前颜色（只读副本）。
    pub fn color(&self) -> Rgba {
        *self.color.borrow()
    }

    /// 用户是否通过辅助窗口改过颜色；取走即清零。
    pub fn take_changed(&mut self) -> bool {
        self.changed.replace(false)
    }

    pub fn is_expanded(&self) -> bool {
        self.expanded
    }

    /// 给 `AppLayout` 的 custom 节点画按钮：左边实色预览框，右边颜色值下拉按钮。
    pub fn view(&self, view: &mut View, theme: &Theme, name: &str) -> NodeId {
        let mut style = theme.drop_down_button();
        style.width = BUTTON_WIDTH;
        style.editable = false;
        style.text = self.summary();
        style.expanded = self.expanded;
        let color = *self.color.borrow();
        let swatch_name = format!("{name}/swatch");
        view.row(StackStyle::gap(SWATCH_GAP), |row| {
            let swatch = row.self_drawing_panel(
                swatch_name,
                SelfDrawingPanelStyle::default(),
                move |panel| draw_swatch(panel, color),
            );
            row.set_width(swatch, SWATCH_SIZE);
            row.set_height(swatch, SWATCH_SIZE);
            row.drop_down_button(name, style);
        })
    }

    pub fn sync(&mut self, ctx: &Context) {
        let closed = self.expanded
            && (self.window.is_none()
                || self.window.is_some_and(|window| !window.is_open())
                || !self.open.get());
        if closed {
            self.window = None;
            self.expanded = false;
            ctx.request_redraw();
        }
    }

    pub fn handle(&mut self, ctx: &Context, event: &AppEvent) {
        match event {
            AppEvent::DropDownButtonChanged { name, expanded } if name == &self.name => {
                if *expanded {
                    self.open(ctx);
                } else {
                    self.close();
                }
            }
            AppEvent::MouseButton { pressed: true, .. }
                if self.expanded && !self.cursor_in_button(ctx) =>
            {
                self.close();
            }
            _ => {}
        }
    }

    pub fn close(&mut self) {
        if let Some(window) = self.window.take() {
            window.close();
        }
        self.expanded = false;
        self.open.set(false);
    }

    /// 主窗口移动 / 缩放后重新贴住按钮。
    pub fn reposition(&self, ctx: &Context) {
        let Some(window) = self.window else {
            return;
        };
        let Some(rect) = ctx.region_screen_rect(&self.name) else {
            return;
        };
        self.place(window, rect);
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

    fn open(&mut self, ctx: &Context) {
        if self.expanded || self.window.is_some() {
            return;
        }
        let Some(rect) = ctx.region_screen_rect(&self.name) else {
            return;
        };
        self.open.set(true);
        let color = *self.color.borrow();
        let popup = ColorPopup::new(
            self.name.clone(),
            ctx.hwnd(),
            Rc::clone(&self.color),
            Rc::clone(&self.open),
            Rc::clone(&self.changed),
            self.use_opacity,
            color,
        );
        let options = WindowOptions {
            title: "选择颜色".to_owned(),
            size: (popup_width(), popup_height(self.use_opacity)),
            minimum_width: None,
            minimum_height: None,
            allow_resize: false,
            top_most: true,
            movable: false,
            shadow: true,
            corner_radius: 8.0,
            use_window_animation: true,
            window_animation_time: 200,
            ..WindowOptions::default()
        };
        let Some(window) = ctx.open_window(options, popup) else {
            self.open.set(false);
            return;
        };
        self.window = Some(window);
        self.expanded = true;
        // 定位用辅助窗口自己的阴影留白，不用 owner 的。
        self.margin = window
            .shadow_margin()
            .unwrap_or_else(|| ctx.shadow_margin());
        self.place(window, rect);
        window.request_redraw();
    }

    fn place(&self, window: WindowId, rect: (i32, i32, i32, i32)) {
        let x = rect.0 - self.margin;
        let y = rect.1 + rect.3 + POPUP_GAP - self.margin;
        unsafe {
            let _ = SetWindowPos(
                HWND(window.raw() as _),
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

impl Drop for QuickColorBox {
    fn drop(&mut self) {
        if let Some(window) = self.window.take() {
            window.close();
        }
    }
}

/// 真实颜色的共享状态 + 辅助窗口里的 RGB(A) 行。
struct ColorPopup {
    name: String,
    owner: HWND,
    color: Rc<RefCell<Rgba>>,
    open: Rc<Cell<bool>>,
    changed: Rc<Cell<bool>>,
    use_opacity: bool,
    /// 按 R / G / B / A 顺序保存编辑框里的文本（保留用户正在输入的原样）。
    texts: [String; 4],
    /// 四个通道各自的数字输入框。
    edits: [TextEditField; 4],
    pointer: Option<(f32, f32)>,
    /// 左键在色盘上按下后，移动鼠标继续选色。
    wheel_drag: bool,
    /// 已经通过 `ShowCursor` 隐藏了指针；松开 / 关窗时按这个标记恢复，避免计数失衡。
    cursor_hidden: bool,
}

/// 通道数字输入框的样式：0–255 整数、关闭输入法。
fn channel_edit_style(theme: &Theme) -> TextEditStyle {
    let mut style = theme.text_edit();
    style.integer_range = Some((0, 255));
    style.text_type = TextType::NumericText;
    style.keep_selection_on_blur = false;
    style
}

impl ColorPopup {
    fn new(
        name: String,
        owner: HWND,
        color: Rc<RefCell<Rgba>>,
        open: Rc<Cell<bool>>,
        changed: Rc<Cell<bool>>,
        use_opacity: bool,
        initial: Rgba,
    ) -> Self {
        let texts: [String; 4] =
            std::array::from_fn(|index| initial.channel(Channel::ALL[index]).to_string());
        let edits: [TextEditField; 4] = std::array::from_fn(|index| {
            let channel = Channel::ALL[index];
            TextEditField::new(
                format!("{name}/edit/{}", channel.suffix()),
                texts[index].clone(),
                channel_edit_style(&Theme::default()),
            )
        });
        Self {
            name,
            owner,
            color,
            open,
            changed,
            use_opacity,
            texts,
            edits,
            pointer: None,
            wheel_drag: false,
            cursor_hidden: false,
        }
    }

    fn set_channel(&mut self, channel: Channel, value: u8) {
        if self.color.borrow().channel(channel) == value {
            return;
        }
        self.color.borrow_mut().set_channel(channel, value);
        self.changed.set(true);
        self.texts[channel.index()] = value.to_string();
        self.edits[channel.index()].set_text(value.to_string());
        self.invalidate_owner();
    }

    fn commit(&mut self, channel: Channel) {
        let value = self.texts[channel.index()]
            .parse::<i32>()
            .unwrap_or(0)
            .clamp(0, 255) as u8;
        self.set_channel(channel, value);
    }

    /// 面板坐标 → 色盘选色；点在圆外返回 `false`。色盘按 HSV 明度 1 绘制，选色也用明度 1。
    fn pick_wheel(&mut self, x: f32, y: f32) -> bool {
        let Some((hue, saturation)) = wheel_pick(x, y) else {
            return false;
        };
        let (r, g, b) = hsv_to_rgb(hue, saturation, 1.0);
        {
            let mut color = self.color.borrow_mut();
            color.r = r;
            color.g = g;
            color.b = b;
        }
        self.texts[0] = r.to_string();
        self.texts[1] = g.to_string();
        self.texts[2] = b.to_string();
        for index in 0..3 {
            self.edits[index].set_text(self.texts[index].clone());
        }
        self.changed.set(true);
        self.invalidate_owner();
        true
    }

    fn invalidate_owner(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.owner), None, false);
        }
    }

    /// 选色时隐藏系统指针，避免指针挡住色盘；按标记配对恢复。
    fn set_cursor_hidden(&mut self, hidden: bool) {
        if self.cursor_hidden == hidden {
            return;
        }
        self.cursor_hidden = hidden;
        unsafe {
            let _ = ShowCursor(!hidden);
        }
    }

    fn close(&self, ctx: &Context) {
        self.invalidate_owner();
        ctx.close();
    }

    fn on_focus(&self, ctx: &Context, event: &AppEvent) {
        if !matches!(event, AppEvent::Focused(false)) {
            return;
        }
        let foreground = unsafe { GetForegroundWindow() };
        let mut foreground_pid = 0u32;
        let mut popup_pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(foreground, Some(&mut foreground_pid));
            GetWindowThreadProcessId(ctx.hwnd(), Some(&mut popup_pid));
        }
        // 数字编辑框是 popup 拥有的独立 RichEdit 宿主，前台会是另一个窗口；
        // 同一进程的窗口都不算“切走应用”。
        if foreground_pid != popup_pid {
            self.close(ctx);
        }
    }
}

impl Drop for ColorPopup {
    fn drop(&mut self) {
        self.set_cursor_hidden(false);
        self.open.set(false);
        self.invalidate_owner();
    }
}

impl Application for ColorPopup {
    fn update(&mut self, ctx: &mut Context) {
        let events = ctx.events().to_vec();
        for event in &events {
            let mut changes: Vec<(usize, String)> = Vec::new();
            let mut commits: Vec<usize> = Vec::new();
            for index in 0..4 {
                let field = &mut self.edits[index];
                let was_focused = field.is_focused();
                field.handle(ctx, event);
                if let Some(text) = field.take_changed() {
                    changes.push((index, text));
                }
                if field.is_focused()
                    && matches!(
                        event,
                        AppEvent::Key {
                            vk: 0x0D,
                            pressed: true
                        }
                    )
                {
                    commits.push(index);
                }
                if was_focused && !field.is_focused() {
                    commits.push(index);
                }
            }
            for (index, text) in changes {
                let channel = Channel::ALL[index];
                self.texts[index] = text.clone();
                if let Ok(value) = text.parse::<u8>() {
                    self.color.borrow_mut().set_channel(channel, value);
                    self.changed.set(true);
                    self.invalidate_owner();
                }
            }
            for index in commits {
                self.commit(Channel::ALL[index]);
            }
            match event {
                AppEvent::SlideRailChanged { name, value } => {
                    if let Some(channel) = channel_of(name, &self.name, "slider") {
                        self.set_channel(channel, (*value).clamp(0, 255) as u8);
                    }
                }
                AppEvent::MouseButton {
                    button: MouseButton::Left,
                    pressed,
                    x,
                    y,
                } => {
                    if *pressed {
                        self.wheel_drag = self.pick_wheel(*x, *y);
                        self.set_cursor_hidden(self.wheel_drag);
                    } else {
                        self.wheel_drag = false;
                        self.set_cursor_hidden(false);
                    }
                }
                AppEvent::Key { vk, pressed: true } if *vk == 0x1B => {
                    self.close(ctx);
                }
                AppEvent::Focused(false) => self.on_focus(ctx, event),
                AppEvent::MouseMoved { x, y } => {
                    self.pointer = Some((*x, *y));
                    if self.wheel_drag {
                        // 拖出圆盘时先把指针放出来，拖回圆盘再隐藏。
                        let inside = self.pick_wheel(*x, *y);
                        self.set_cursor_hidden(inside);
                    }
                }
                AppEvent::MouseLeft => {
                    self.pointer = None;
                    if self.wheel_drag {
                        self.set_cursor_hidden(false);
                    }
                }
                _ => {}
            }
        }
        for field in &self.edits {
            field.sync_ime(ctx);
            field.request_caret_redraw(ctx);
        }
        if !self.edits.iter().any(TextEditField::is_focused) {
            ctx.set_ime_disabled(false);
        }
    }

    fn view(&mut self, ctx: &Context) -> Document {
        let (width, height) = ctx.size();
        let theme = Theme::default();
        let color = *self.color.borrow();
        let mut view = View::new(width, height);
        view.set_dpi(ctx.dpi());
        if let Some((x, y)) = self.pointer {
            view.pointer(x, y);
        }
        view.background_rounded(theme.background, 10.0);

        let wheel_name = format!("{}/wheel", self.name);
        let preview_name = format!("{}/preview", self.name);
        let name = self.name.clone();
        let use_opacity = self.use_opacity;
        let preview_text = contrast_text(blend_over(color, theme.surface));
        view.column(
            StackStyle {
                gap: 0.0,
                padding: Edges::all(POPUP_PADDING),
            },
            |ui| {
                ui.row(StackStyle::gap(POPUP_GAP_X), |top| {
                    let wheel = top.self_drawing_panel(
                        wheel_name.clone(),
                        SelfDrawingPanelStyle::default(),
                        move |panel| draw_wheel(panel, color),
                    );
                    top.set_width(wheel, WHEEL_PANEL);
                    top.set_height(wheel, WHEEL_PANEL);
                    // 行默认垂直居中；透明色盘必须固定在左上角，鼠标选色坐标才和画出来的圆一致。
                    top.set_align_self(wheel, Align::Start);

                    let right = top.column(StackStyle::gap(PREVIEW_GAP), |right| {
                        let preview = right.self_drawing_panel(
                            preview_name.clone(),
                            SelfDrawingPanelStyle::default(),
                            move |panel| draw_preview(panel, color, use_opacity, preview_text),
                        );
                        right.set_width(preview, PREVIEW_WIDTH);
                        right.set_height(preview, PREVIEW_HEIGHT);

                        let rows = right.column(StackStyle::gap(SLIDER_ROW_GAP), |rows| {
                            for channel in Channel::ALL {
                                if channel == Channel::Alpha && !use_opacity {
                                    continue;
                                }
                                let row = rows.row(StackStyle::gap(CHANNEL_GAP), |line| {
                                    let label = line.label(channel.label(), theme.muted());
                                    line.set_align_self(label, Align::Center);

                                    let mut rail = theme.numeric_slide_rail();
                                    rail.value = i64::from(color.channel(channel));
                                    rail.minimum = 0;
                                    rail.maximum = 255;
                                    rail.width = SLIDER_WIDTH;
                                    let slider = line.numeric_slide_rail(
                                        format!("{name}/slider/{}", channel.suffix()),
                                        rail,
                                    );
                                    line.set_align_self(slider, Align::Center);

                                    let edit = self.edits[channel.index()].view(line);
                                    line.set_width(edit, EDIT_WIDTH);
                                });
                                rows.set_height(row, SLIDER_ROW_HEIGHT);
                            }
                        });
                        right.set_width(rows, PREVIEW_WIDTH);
                    });
                    top.set_width(right, PREVIEW_WIDTH);
                    top.set_align_self(right, Align::Start);
                });
            },
        );

        view.build_with_shaper(ctx)
    }
}

/// 主按钮左边的实色预览框：黑边、连续曲率圆角 8、内部填充当前颜色。
///
/// 外框与黑边都先吸附到物理像素：直边落在整像素上，1px 边框不发虚；圆角用 CloudUI
/// 的超椭圆路径（连续曲率），不用 GDI / tiny-skia 的圆弧圆角。
fn draw_swatch(panel: &mut SelfDrawingPanelContext<'_>, color: Rgba) {
    let scale = panel.scale().max(1.0);
    let snap = |value: f32| (value * scale).round() / scale;
    let size = snap(panel.width().min(panel.height())).max(1.0);
    let radius = snap(SWATCH_RADIUS);
    let border = SWATCH_BORDER_PX / scale;
    panel.push(Element::Path {
        commands: super::ring_path(0.0, 0.0, size, size, radius, border),
        color: Color::rgb(0, 0, 0),
    });
    let inset = border;
    let inner = (size - inset * 2.0).max(0.0);
    let inner_radius = (radius - inset).max(0.0);
    let fill = super::squircle_path(inset, inset, inner, inner, inner_radius);
    panel.push(Element::Path {
        commands: fill.clone(),
        color: Color::rgb(255, 255, 255),
    });
    panel.push(Element::Path {
        commands: fill,
        color: color.color(),
    });
}

/// 右上角颜色预览：透明栅格 + 叠在上面的 RGBA 颜色 + 居中十六进制文字。
fn draw_preview(
    panel: &mut SelfDrawingPanelContext<'_>,
    color: Rgba,
    use_opacity: bool,
    text_color: Color,
) {
    let width = panel.width();
    let height = panel.height();
    let scale = panel.scale();
    let pixels_w = (width * scale).round().max(1.0) as u32;
    let pixels_h = (height * scale).round().max(1.0) as u32;
    let cell = (CHECKER_CELL * scale).round().max(1.0) as u32;
    if let Some(image) = checkerboard_pixmap(pixels_w, pixels_h, PREVIEW_RADIUS * scale, cell) {
        panel.push(Element::Image {
            x: 0.0,
            y: 0.0,
            width,
            height,
            image: std::sync::Arc::new(image),
        });
    }
    panel.rect(
        Rect::new(0.0, 0.0, width, height),
        PREVIEW_RADIUS,
        color.color(),
    );
    panel.text_centered(
        color.hex(use_opacity),
        Rect::new(0.0, 0.0, width, height),
        SelfDrawingPanelText::new(16.0, text_color),
    );
}

/// 把带 alpha 的颜色叠到不透明底色上，用于选预览文字的对比色。
fn blend_over(color: Rgba, background: Color) -> Color {
    let alpha = f32::from(color.a) / 255.0;
    let mix = |front: u8, back: u8| {
        (f32::from(front) * alpha + f32::from(back) * (1.0 - alpha)).round() as u8
    };
    Color::rgb(
        mix(color.r, background.r),
        mix(color.g, background.g),
        mix(color.b, background.b),
    )
}

fn contrast_text(color: Color) -> Color {
    let luma = 0.299 * f32::from(color.r) + 0.587 * f32::from(color.g) + 0.114 * f32::from(color.b);
    if luma > 150.0 {
        Color::rgb(24, 24, 28)
    } else {
        Color::rgb(255, 255, 255)
    }
}

/// 左上角的 HSV 圆盘 + 当前颜色位置标记。
fn draw_wheel(panel: &mut SelfDrawingPanelContext<'_>, color: Rgba) {
    let offset = (panel.width() - WHEEL_SIZE).max(0.0) * 0.5;
    let pixels = (WHEEL_SIZE * panel.scale()).round().max(1.0) as u32;
    if let Some(image) = hsv_wheel_pixmap(pixels) {
        panel.push(Element::Image {
            x: offset,
            y: offset,
            width: WHEEL_SIZE,
            height: WHEEL_SIZE,
            image: std::sync::Arc::new(image),
        });
    }

    let (hue, saturation, _) = rgb_to_hsv(color.r, color.g, color.b);
    let radius = WHEEL_SIZE * 0.5;
    let angle = hue * TAU;
    let center = offset + radius;
    // 手柄和选色使用同一个半径比例：点在手柄上算出来的饱和度不变，不会越点越往中心漂。
    let cx = center + angle.cos() * saturation * radius;
    let cy = center + angle.sin() * saturation * radius;
    panel.circle(cx, cy, 4.5, Color::rgba(0, 0, 0, 180));
    panel.circle(cx, cy, 3.0, Color::rgba(255, 255, 255, 230));
}

fn hsv_to_rgb(hue: f32, saturation: f32, value: f32) -> (u8, u8, u8) {
    let h = hue.rem_euclid(1.0) * 6.0;
    let sector = h.floor() as i32;
    let f = h - sector as f32;
    let p = value * (1.0 - saturation);
    let q = value * (1.0 - saturation * f);
    let t = value * (1.0 - saturation * (1.0 - f));
    let (r, g, b) = match sector.rem_euclid(6) {
        0 => (value, t, p),
        1 => (q, value, p),
        2 => (p, value, t),
        3 => (p, q, value),
        4 => (t, p, value),
        _ => (value, p, q),
    };
    (
        (r * 255.0).round() as u8,
        (g * 255.0).round() as u8,
        (b * 255.0).round() as u8,
    )
}

/// RGB → HSV；色相 / 饱和度为 0–1。
fn rgb_to_hsv(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let r = f32::from(r) / 255.0;
    let g = f32::from(g) / 255.0;
    let b = f32::from(b) / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let hue = if delta <= f32::EPSILON {
        0.0
    } else if max == r {
        ((g - b) / delta).rem_euclid(6.0) / 6.0
    } else if max == g {
        ((b - r) / delta + 2.0) / 6.0
    } else {
        ((r - g) / delta + 4.0) / 6.0
    };
    let saturation = if max <= f32::EPSILON {
        0.0
    } else {
        delta / max
    };
    (hue, saturation, max)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_is_uppercase_and_follows_use_opacity() {
        let color = Rgba::new(0x33, 0xCC, 0xFF, 0x80);
        assert_eq!(color.hex(false), "#33CCFF");
        assert_eq!(color.hex(true), "#8033CCFF");
    }

    #[test]
    fn popup_height_grows_for_the_alpha_row() {
        assert_eq!(popup_width(), 466.0);
        // RGB 时右侧列比 170 色盘矮，窗口仍由色盘决定；alpha 行加上后右侧列更高。
        assert_eq!(popup_height(false), 24.0 + 170.0);
        assert_eq!(
            popup_height(true),
            24.0 + 34.0 + 10.0 + 4.0 * 34.0 + 3.0 * 8.0
        );
    }

    #[test]
    fn color_channels_round_trip() {
        let mut color = Rgba::new(1, 2, 3, 4);
        for channel in Channel::ALL {
            color.set_channel(channel, 9);
            assert_eq!(color.channel(channel), 9);
        }
    }

    #[test]
    fn the_swatch_and_button_fit_the_theme_page_slot() {
        assert_eq!(SWATCH_SIZE + SWATCH_GAP + BUTTON_WIDTH, 200.0);
        assert_eq!(SWATCH_SIZE, 30.0);
        assert_eq!(SWATCH_RADIUS, 8.0);
    }

    #[test]
    fn wheel_pick_matches_the_drawn_handle_position() {
        let center = POPUP_PADDING + WHEEL_PANEL * 0.5;
        let radius = WHEEL_SIZE * 0.5;
        for hue in [0.0, 0.125, 0.5, 0.875] {
            for saturation in [0.0, 0.25, 0.8, 1.0] {
                let angle = hue * TAU;
                let x = center + angle.cos() * saturation * radius;
                let y = center + angle.sin() * saturation * radius;
                let (picked_hue, picked_saturation) = wheel_pick(x, y).expect("圆内");
                if saturation > 0.0 {
                    assert!((picked_hue - hue).abs() < 0.001, "{hue} → {picked_hue}");
                }
                assert!((picked_saturation - saturation).abs() < 0.001);
            }
        }
        assert!(wheel_pick(center + radius + 1.0, center).is_none());
    }
}
