//! 下拉选择：下拉式按钮 + 辅助列表窗口（内置文本列表）。
//!
//! 用法：
//!
//! ```ignore
//! // 状态
//! combo: cloud_ui::ComboBox,
//!
//! // update：每帧先 sync（吸收列表选择 / 应用尺寸变化），再把主窗口事件交给它
//! self.combo.sync(ctx);
//! for event in ctx.events() {
//!     self.combo.handle(ctx, event);
//! }
//! if let Some(index) = self.combo.take_changed() {
//!     // 用户选了新的一项
//! }
//! if let Some(text) = self.combo.take_text_changed() {
//!     // 可编辑模式提交了新文字
//! }
//!
//! // view
//! self.combo.view(&mut view);
//! ```
//!
//! 列表窗口是普通独立窗口（`Context::open_window`）且 `no_activate`：展开时不抢键盘焦点。
//! 可编辑模式（`ComboBoxStyle.button.editable = true`）允许输入过滤，Enter / 点回主窗口 /
//! 失焦时把当前输入提交为文字；Esc 取消本次输入。点行 / Esc / 点回主窗口 / 失焦都会收起。

use std::cell::RefCell;
use std::rc::Rc;

use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_RETURN};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetForegroundWindow, GetWindowRect, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
    SetWindowPos,
};

use cloud_ui_core::NodeId;
use cloud_ui_render::{Document, ScrollHandle, TextListStyle, visible_items};
use cloud_ui_text::Editor;

use crate::app::{AppEvent, Application, Context, WindowId, WindowOptions};
use crate::monitor;
use crate::render_settings::RenderSettings;
use crate::view::text_edit::TextGeometry;
use crate::view::{DropDownButtonStyle, TextEditStyle, TextListState, Theme, View};

/// 下拉按钮与列表窗口的样式。
#[derive(Debug, Clone)]
pub struct ComboBoxStyle {
    /// 按钮外观；`text` / `editable` / `enabled` / `expanded` 由 [`ComboBox`] 每次绘制时覆盖。
    /// `button.editable = true` 表示可输入过滤。
    pub button: DropDownButtonStyle,
    /// 列表里的文本样式；`width` / `height` / `auto_height` 由 [`ComboBox`] 覆盖。
    pub list: TextListStyle,
    /// 列表窗口背景（列表 `fill` 为 `None` 时用它），以及禁用态配色来源。
    pub theme: Theme,
    /// 列表最大高度（点）。
    pub max_list_height: f32,
    /// 列表窗口的字体 / 缩放设置。
    pub render_settings: RenderSettings,
}

impl Default for ComboBoxStyle {
    fn default() -> Self {
        Self {
            button: DropDownButtonStyle::default(),
            list: TextListStyle::default(),
            theme: Theme::default(),
            max_list_height: 240.0,
            render_settings: RenderSettings::default(),
        }
    }
}

/// 与列表窗口共享的状态。
#[derive(Default)]
struct Shared {
    items: Vec<String>,
    query: String,
    selected: Option<usize>,
    pending: Option<usize>,
    /// 列表窗口请求的逻辑高度；窗口客户区按物理像素回算可能略小，排版以它为准。
    layout_height: f32,
}

/// 一个可复用的下拉选择框。
pub struct ComboBox {
    name: String,
    items: Vec<String>,
    selected: Option<usize>,
    /// 已提交的文字：不可编辑时是选中项（或空），可编辑时允许任意输入。
    value: String,
    placeholder: String,
    /// 可编辑模式当前的输入串，同时作为列表过滤串。
    query: String,
    expanded: bool,
    enabled: bool,
    /// 展开期间是否锁住列表快照：`true` 时外部改 `items` 不影响已打开的列表。
    lock_items: bool,
    style: ComboBoxStyle,
    scroll: ScrollHandle,
    window: Option<WindowId>,
    shared: Rc<RefCell<Shared>>,
    changed: Option<usize>,
    changed_text: Option<String>,
    button_rect: Option<(i32, i32, i32, i32)>,
    list_height: f32,
    margin: i32,
    geometry_dirty: bool,
    /// 可编辑模式的编辑状态；`view` 直接画它，AppLayout 把同一个 `Rc` 接进焦点 / IME 流程。
    editor: Rc<RefCell<Editor>>,
    geometry: Rc<TextGeometry>,
    /// 编辑器上次被观察到的文字；用户真的删改后才重新过滤列表。
    last_editor_text: String,
    /// 当前是否正在编辑（由 `AppLayout` 每帧写入）。
    editing: bool,
    /// 光标是否可见（由 `AppLayout` 的光标闪烁状态写入）。
    caret_visible: bool,
}

impl ComboBox {
    /// 建一个下拉框；`name` 同时是按钮命中区域名与列表控件的名字前缀。
    pub fn new(name: impl Into<String>, items: Vec<String>, style: ComboBoxStyle) -> Self {
        let shared = Rc::new(RefCell::new(Shared {
            items: items.clone(),
            ..Shared::default()
        }));
        Self {
            name: name.into(),
            items,
            selected: None,
            value: String::new(),
            placeholder: String::new(),
            query: String::new(),
            expanded: false,
            enabled: true,
            lock_items: true,
            style,
            scroll: ScrollHandle::new(0.0),
            window: None,
            shared,
            changed: None,
            changed_text: None,
            button_rect: None,
            list_height: 0.0,
            margin: 0,
            geometry_dirty: false,
            editor: Rc::new(RefCell::new(Editor::new(""))),
            geometry: Rc::new(TextGeometry::default()),
            last_editor_text: String::new(),
            editing: false,
            caret_visible: false,
        }
    }

    /// 禁用后按钮变灰、不产生命中区域（不会派 `DropDownButtonChanged`）；已展开的列表收起。
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.cancel_edit();
            self.close_window();
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// 未选中时按钮上显示的文字（可编辑模式下不显示 placeholder）。
    pub fn set_placeholder(&mut self, text: impl Into<String>) {
        self.placeholder = text.into();
    }

    /// 选项；展开期间默认锁住列表快照（`lock_items = true`），不会影响已打开的列表。
    pub fn set_items(&mut self, items: Vec<String>) {
        let locked = self.expanded && self.lock_items;
        self.items = items;
        if self.selected.is_some_and(|index| index >= self.items.len()) {
            self.selected = None;
        }
        if let Some(index) = self.selected {
            self.value = self.items[index].clone();
        } else if !self.editable() {
            self.value.clear();
        }
        if self.editable() && (!self.editing || self.query.is_empty()) {
            self.set_editor_text(self.value.clone());
        }
        {
            let mut shared = self.shared.borrow_mut();
            shared.selected = self.selected;
            if !locked {
                shared.items = self.items.clone();
            }
        }
        if !locked {
            if self.expanded {
                self.geometry_dirty = true;
            }
            self.refresh();
        }
    }

    /// 展开期间是否锁住列表：缺省 `true`。改成 `false` 时如果列表正开着，会立刻同步当前 `items`。
    pub fn set_lock_items(&mut self, lock: bool) {
        self.lock_items = lock;
        if !lock && self.expanded {
            self.shared.borrow_mut().items = self.items.clone();
            self.geometry_dirty = true;
            self.refresh();
        }
    }

    pub fn lock_items(&self) -> bool {
        self.lock_items
    }

    pub fn items(&self) -> &[String] {
        &self.items
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    /// 外部选中一项；可编辑模式会清掉过滤串，按钮显示整项文字。
    pub fn set_selected(&mut self, index: Option<usize>) {
        self.selected = index.filter(|index| *index < self.items.len());
        self.value = self
            .selected
            .map(|index| self.items[index].clone())
            .unwrap_or_default();
        self.query.clear();
        if self.editable() {
            self.set_editor_text(self.value.clone());
        }
        {
            let mut shared = self.shared.borrow_mut();
            shared.selected = self.selected;
            shared.query.clear();
        }
        self.refresh();
    }

    /// 已提交的文字（可编辑模式里没有选中项时就是用户输入）。
    pub fn text(&self) -> &str {
        &self.value
    }

    /// 外部写入文字；能在选项里找到完全相同的项就同时选中它。
    pub fn set_text(&mut self, text: impl Into<String>) {
        self.value = text.into();
        self.selected = self.items.iter().position(|item| item == &self.value);
        self.query.clear();
        if self.editable() {
            self.set_editor_text(self.value.clone());
        }
        {
            let mut shared = self.shared.borrow_mut();
            shared.selected = self.selected;
            shared.query.clear();
        }
        self.refresh();
    }

    /// 当前显示的文字（没选中时是 placeholder）。
    pub fn selected_text(&self) -> &str {
        self.selected
            .and_then(|index| self.items.get(index))
            .map(String::as_str)
            .filter(|text| !text.is_empty())
            .unwrap_or(&self.placeholder)
    }

    pub fn is_expanded(&self) -> bool {
        self.expanded
    }

    /// 收起列表；不改变 `enabled` / 选中项 / 已提交文字。
    pub fn close(&mut self) {
        self.close_window();
    }

    pub fn style(&self) -> &ComboBoxStyle {
        &self.style
    }

    pub fn style_mut(&mut self) -> &mut ComboBoxStyle {
        &mut self.style
    }

    /// 把 AppLayout 的焦点 / 光标闪烁状态同步给按钮绘制。
    pub(crate) fn set_display_state(&mut self, editing: bool, caret_visible: bool) {
        self.editing = editing;
        self.caret_visible = caret_visible;
    }

    /// 可编辑模式的编辑器 / 几何 / 排版样式；非可编辑时返回 `None`。
    pub(crate) fn edit_state(
        &self,
    ) -> Option<(Rc<RefCell<Editor>>, Rc<TextGeometry>, TextEditStyle)> {
        if !self.editable() {
            return None;
        }
        let button = &self.style.button;
        let style = TextEditStyle {
            height: button.height,
            radius: 0.0,
            fill: None,
            border: None,
            border_width: 0.0,
            text_color: Some(button.text_color),
            caret_color: Some(button.text_color),
            size: button.size,
            ..TextEditStyle::default()
        };
        Some((Rc::clone(&self.editor), Rc::clone(&self.geometry), style))
    }

    fn set_editor_text(&mut self, text: impl Into<String>) {
        let text = text.into();
        self.editor.borrow_mut().set_text(&text);
        // 外部提交 / 取消 / 选中：不是用户输入，不触发列表过滤。
        self.last_editor_text = text;
    }

    /// 把编辑器的当前文字吸进过滤串；只有用户真的改了文字才动列表。
    fn sync_editor(&mut self, ctx: &Context) {
        if !self.editable() || !self.editing {
            return;
        }
        let text = self.editor.borrow().text().to_owned();
        if text == self.last_editor_text {
            return;
        }
        self.last_editor_text = text.clone();
        self.apply_query(ctx, text);
    }

    fn apply_query(&mut self, ctx: &Context, text: String) {
        self.query = text;
        {
            let mut shared = self.shared.borrow_mut();
            shared.query = self.query.clone();
            shared.selected = self.selected;
        }
        if self.expanded {
            self.geometry_dirty = true;
            self.refresh();
            self.resize(ctx);
        } else if !self.query.is_empty() {
            self.open(ctx);
        }
    }

    /// 把下拉按钮画进 `view`；名字就是 `ComboBox::new` 的 `name`。
    pub fn view(&self, view: &mut View) -> NodeId {
        let mut style = self.style.button.clone();
        style.editable = self.editable() && self.enabled;
        style.enabled = self.enabled;
        style.expanded = self.expanded;
        style.text = if style.editable {
            self.editor.borrow().text().to_owned()
        } else {
            self.selected_text().to_owned()
        };
        if !self.enabled {
            style.background = self.style.theme.surface_alt;
            style.text_color = self.style.theme.muted;
            style.chevron_color = self.style.theme.muted;
        }
        if style.editable {
            view.drop_down_button_edit(
                self.name.clone(),
                style,
                Some(Rc::clone(&self.editor)),
                Some(Rc::clone(&self.geometry)),
                self.editing,
                self.caret_visible,
            )
        } else {
            view.drop_down_button(self.name.clone(), style)
        }
    }

    /// 每帧调用：吸收列表窗口已写回的选择、清理已关闭的列表、应用尺寸变化。
    pub fn sync(&mut self, ctx: &Context) {
        self.sync_pending();
        self.sync_editor(ctx);
        if self.geometry_dirty && self.window.is_some() {
            self.resize(ctx);
        }
    }

    /// 处理主窗口事件：展开 / 收起、输入过滤、提交、跟随移动 / 尺寸、滚轮转发。
    pub fn handle(&mut self, ctx: &Context, event: &AppEvent) {
        self.sync(ctx);
        if !self.enabled {
            return;
        }
        match event {
            AppEvent::DropDownButtonChanged { name, expanded } if *name == self.name => {
                if *expanded {
                    self.open(ctx);
                } else {
                    self.commit_text();
                    self.close_window();
                }
            }
            // 自绘编辑框：Enter 提交、Esc 取消；失焦 / 点别处也提交。
            AppEvent::Key { vk, pressed: true } if self.editable() && *vk == VK_RETURN.0 as u32 => {
                self.commit_text();
                self.close_window();
            }
            AppEvent::Key { vk, pressed: true } if self.editable() && *vk == VK_ESCAPE.0 as u32 => {
                self.cancel_edit_and_close();
            }
            AppEvent::Moved => self.on_moved(ctx),
            AppEvent::Resized { .. } if self.window.is_some() => {
                self.geometry_dirty = true;
                self.resize(ctx);
            }
            AppEvent::MouseWheel { delta } if self.window.is_some() && self.cursor_in_list() => {
                self.scroll_list(*delta)
            }
            AppEvent::Key { vk, pressed: true }
                if self.window.is_some() && *vk == VK_ESCAPE.0 as u32 =>
            {
                self.cancel_edit_and_close()
            }
            AppEvent::MouseButton { pressed: true, .. }
                if (self.editing || self.window.is_some()) && !self.cursor_in_button(ctx) =>
            {
                self.commit_text();
                self.close_window()
            }
            AppEvent::Focused(false)
                if (self.editing || self.window.is_some())
                    && !self.foreground_is_owner_or_popup(ctx) =>
            {
                self.commit_text();
                self.close_window()
            }
            _ => {}
        }
    }

    /// 用户选了新的一项时返回它（只返回一次）。
    pub fn take_changed(&mut self) -> Option<usize> {
        self.changed.take()
    }

    /// 可编辑模式提交了新文字时返回它（只返回一次）。
    pub fn take_text_changed(&mut self) -> Option<String> {
        self.changed_text.take()
    }

    fn editable(&self) -> bool {
        self.style.button.editable
    }

    /// 把可编辑模式的输入提交成 `value`；能完全匹配某一项时同时选中它。
    fn commit_text(&mut self) {
        if !self.editable() {
            return;
        }
        let text = self.editor.borrow().text().to_owned();
        if text.is_empty() {
            return;
        }
        let previous = self.value.clone();
        self.value = text.clone();
        self.selected = self.items.iter().position(|item| item == &text);
        self.query.clear();
        self.last_editor_text = text.clone();
        {
            let mut shared = self.shared.borrow_mut();
            shared.selected = self.selected;
            shared.query.clear();
        }
        if previous != self.value {
            self.changed_text = Some(text);
        }
    }

    fn cancel_edit(&mut self) {
        if !self.query.is_empty() {
            self.query.clear();
            self.shared.borrow_mut().query.clear();
        }
        if self.editable() {
            self.set_editor_text(self.value.clone());
        }
    }

    fn cancel_edit_and_close(&mut self) {
        self.cancel_edit();
        self.close_window();
    }

    fn sync_pending(&mut self) {
        let had_pending = self.shared.borrow().pending.is_some();
        self.take_pending();
        if had_pending {
            self.close_window();
            return;
        }
        if let Some(window) = self.window
            && !window.is_open()
        {
            self.window = None;
            self.expanded = false;
            self.geometry_dirty = false;
        }
    }

    fn take_pending(&mut self) {
        let (pending, text) = {
            let mut shared = self.shared.borrow_mut();
            let pending = shared.pending.take();
            let text = pending.and_then(|index| shared.items.get(index).cloned());
            (pending, text)
        };
        if pending.is_none() {
            return;
        }
        let selected = pending.and_then(|index| {
            let text = text.as_ref()?;
            if self.items.get(index) == Some(text) {
                Some(index)
            } else {
                self.items.iter().position(|item| item == text)
            }
        });
        let value = selected
            .map(|index| self.items[index].clone())
            .unwrap_or_default();
        self.selected = selected;
        self.changed = selected;
        if self.value != value {
            self.value = value;
            self.changed_text = Some(self.value.clone());
        }
        self.query.clear();
        if self.editable() {
            self.set_editor_text(self.value.clone());
        }
        let mut shared = self.shared.borrow_mut();
        shared.selected = selected;
        shared.query.clear();
    }

    fn close_window(&mut self) {
        if let Some(window) = self.window.take() {
            window.close();
        }
        self.expanded = false;
        self.geometry_dirty = false;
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
        self.place(ctx, false);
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

    fn cursor_in_list(&self) -> bool {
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

    /// 主窗口替列表收滚轮时转给列表窗口，由它自己的滚动条做平滑动画。
    fn scroll_list(&self, delta: f32) {
        if let Some(window) = self.window {
            window.scroll_by(delta * 3.0);
        }
    }

    fn open(&mut self, ctx: &Context) {
        if self.window.is_some() || self.items.is_empty() || !self.enabled {
            return;
        }
        let Some(rect) = ctx.region_screen_rect(&self.name) else {
            return;
        };
        let (_, height) = list_metrics(
            &self.items,
            &self.query,
            &self.style.list,
            self.style.max_list_height,
        );
        self.list_height = height;
        self.scroll_to_selected(height);
        {
            let mut shared = self.shared.borrow_mut();
            shared.items = self.items.clone();
            shared.query = self.query.clone();
            shared.selected = self.selected;
            shared.pending = None;
            shared.layout_height = height;
        }

        let scale = ctx.dpi() as f32 / 96.0;
        let width = rect.2 as f32 / scale;
        let mut list_style = self.style.list;
        list_style.width = Some(width);
        list_style.height = Some(height);
        list_style.auto_height = false;
        // 窗口高度已经按 `max_visible_items` / `max_list_height` 算好；列表本体铺满固定视口即可，
        // 否则过滤后行数变少时列表会缩在窗口上半截。
        list_style.max_visible_items = 0;

        let list = ComboList {
            name: self.name.clone(),
            owner: ctx.hwnd(),
            shared: Rc::clone(&self.shared),
            style: list_style,
            scroll: self.scroll.clone(),
            pointer: None,
        };
        let options = WindowOptions {
            title: self.name.clone(),
            size: (width, height),
            minimum_width: None,
            minimum_height: None,
            allow_resize: false,
            top_most: true,
            no_activate: true,
            movable: false,
            shadow: true,
            corner_radius: 8.0,
            use_window_animation: true,
            window_animation_time: 200,
            render_settings: self.style.render_settings.clone(),
            ..WindowOptions::default()
        };
        let Some(window) = ctx.open_window(options, list) else {
            return;
        };
        self.window = Some(window);
        self.expanded = true;
        self.geometry_dirty = false;
        // 用辅助窗口自己的阴影留白，而不是 owner 的：owner 可能是系统边框主窗口。
        self.margin = window
            .shadow_margin()
            .unwrap_or_else(|| ctx.shadow_margin());
        self.button_rect = Some(rect);
        self.place(ctx, true);
    }

    fn resize(&mut self, ctx: &Context) {
        self.geometry_dirty = false;
        let Some(window) = self.window else {
            return;
        };
        if !window.is_open() {
            return;
        }
        let Some(rect) = ctx.region_screen_rect(&self.name) else {
            return;
        };
        self.button_rect = Some(rect);
        let (_, height) = list_metrics(
            &self.items,
            &self.query,
            &self.style.list,
            self.style.max_list_height,
        );
        self.list_height = height;
        self.shared.borrow_mut().layout_height = height;
        self.scroll_to_selected(height);
        self.clamp_scroll();
        self.place(ctx, true);
        self.refresh();
    }

    fn clamp_scroll(&self) {
        scroll_by(
            &self.shared.borrow(),
            &self.style.list,
            self.list_height,
            &self.scroll,
            0.0,
        );
    }

    fn scroll_to_selected(&self, list_height: f32) {
        let Some(index) = self.selected else {
            return;
        };
        let visible = visible_items(&self.items, &self.query, false);
        let Some(position) = visible.iter().position(|item| *item == index) else {
            return;
        };
        let row = self.style.list.row_height + self.style.list.gap;
        let max = list_max_scroll(&self.items, &self.query, &self.style.list, list_height);
        self.scroll.set((position as f32 * row).clamp(0.0, max));
    }

    /// 把列表窗口放到按钮正下方，左侧与按钮左侧对齐、宽度与按钮一致；
    /// 下方放不下就翻到上方，再不行夹进工作区。`resize = true` 时连同窗口尺寸一起设置。
    fn place(&self, ctx: &Context, resize: bool) {
        let (Some(window), Some(rect)) = (self.window, self.button_rect) else {
            return;
        };
        let scale = ctx.dpi() as f32 / 96.0;
        let margin = self.margin;
        let work = monitor::work_area_near(POINT {
            x: rect.0,
            y: rect.1,
        });
        // 向上取整：物理像素四舍五入少 1px 会让列表视口装不下最后一行，最后一项被挤出。
        let content_height = (self.list_height * scale).ceil() as i32;
        let window_width = rect.2 + margin * 2;
        let window_height = content_height + margin * 2;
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
        // 内容区左侧 = 按钮左侧；窗口外框再减掉阴影留白。
        let x = rect.0 - margin;

        let hwnd = HWND(window.raw() as *mut _);
        let (width, height, flags) = if resize {
            (window_width, window_height, SWP_NOZORDER | SWP_NOACTIVATE)
        } else {
            (0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE)
        };
        unsafe {
            let _ = SetWindowPos(hwnd, None, x, y, width, height, flags);
        }
    }
}

fn list_metrics(
    items: &[String],
    query: &str,
    style: &TextListStyle,
    max_height: f32,
) -> (usize, f32) {
    let rows = visible_items(items, query, false).len().max(1);
    // 窗口高度要连边框和内边距一起算：只算内容会差一两个像素，列表因此多出滚动条，
    // `auto_item_gap_averaging` 再把可见行摊开，最后一行就被挤出视口 —— 看起来像少了选项。
    let chrome = (style.edge() + style.content_gap.max(0.0)) * 2.0;
    // `max_visible_items` 优先：高度按行数算，不再看 `max_list_height`。
    // 下拉里的列表窗口固定 `auto_height = false`，内衬按 `content_gap` 算，这里保持一致。
    if style.max_visible_items > 0 {
        let shown = rows.min(style.max_visible_items);
        let content =
            shown as f32 * style.row_height + shown.saturating_sub(1) as f32 * style.gap + chrome;
        return (rows, content);
    }
    let content =
        rows as f32 * style.row_height + rows.saturating_sub(1) as f32 * style.gap + chrome;
    let height = content.min(max_height).max(style.row_height + chrome);
    (rows, height)
}

/// 下拉列表排版用的逻辑高度：优先用 open / resize 算出的请求高度，避免窗口客户区按 DPI 取整后偏小。
fn list_layout_height(requested: Option<f32>, window: f32) -> f32 {
    requested.unwrap_or(window)
}

fn list_max_scroll(items: &[String], query: &str, style: &TextListStyle, viewport: f32) -> f32 {
    let rows = visible_items(items, query, false).len();
    let content = rows as f32 * style.row_height
        + rows.saturating_sub(1) as f32 * style.gap
        + style.content_gap * 2.0;
    (content - viewport).max(0.0)
}

/// 按滚轮格数（`delta`，120 = 1 格）滚动列表，一格 3 行。
fn scroll_by(
    shared: &Shared,
    style: &TextListStyle,
    viewport: f32,
    scroll: &ScrollHandle,
    delta: f32,
) {
    let max = list_max_scroll(&shared.items, &shared.query, style, viewport);
    let step = (style.row_height + style.gap).max(1.0) * 3.0;
    scroll.set((scroll.get() - delta * step).clamp(0.0, max));
}

/// 列表窗口里的应用。
struct ComboList {
    name: String,
    owner: HWND,
    shared: Rc<RefCell<Shared>>,
    style: TextListStyle,
    scroll: ScrollHandle,
    pointer: Option<(f32, f32)>,
}

impl ComboList {
    fn wake_owner(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.owner), None, false);
        }
    }

    fn close(&self, ctx: &Context) {
        self.wake_owner();
        ctx.close();
    }
}

impl Application for ComboList {
    fn update(&mut self, ctx: &mut Context) {
        for event in ctx.events() {
            match event {
                AppEvent::RegionClicked(action) => {
                    if let Some(index) = action
                        .strip_prefix(&format!("{}#", self.name))
                        .and_then(|suffix| suffix.parse::<usize>().ok())
                    {
                        self.shared.borrow_mut().pending = Some(index);
                        self.close(ctx);
                    }
                }
                AppEvent::Key { vk, pressed: true } if *vk == VK_ESCAPE.0 as u32 => self.close(ctx),
                AppEvent::MouseWheel { delta } => {
                    let shared = self.shared.borrow();
                    scroll_by(&shared, &self.style, ctx.size().1, &self.scroll, *delta);
                }
                AppEvent::MouseMoved { x, y } => self.pointer = Some((*x, *y)),
                AppEvent::MouseLeft => self.pointer = None,
                _ => {}
            }
        }
    }

    fn view(&mut self, ctx: &Context) -> Document {
        let (width, height) = ctx.size();
        let shared = self.shared.borrow();
        // 排版高度以 open / resize 算出的请求高度为准：窗口客户区按物理像素换算回来可能少零点几像素，
        // 直接拿来排版会让列表误判装不下、把最后一行挤出视口并由均分间隙制造空白。
        let layout_height = list_layout_height(
            (shared.layout_height > 0.0).then_some(shared.layout_height),
            height,
        );
        let mut view = View::new(width, layout_height);
        // 列表自己会画圆角填充和边框；窗口不再铺一层方形背景，避免缩放后
        // 在底部两个角露出第二层圆角。
        if let Some((x, y)) = self.pointer {
            view.pointer(x, y);
        }
        let mut style = self.style;
        style.width = Some(width);
        style.height = Some(layout_height);
        style.auto_height = false;
        let state = TextListState {
            selected: shared.selected,
            scroll: self.scroll.clone(),
            h_scroll: ScrollHandle::new(0.0),
        };
        view.text_list(
            self.name.clone(),
            &shared.items,
            &shared.query,
            false,
            style,
            state,
        );
        view.build_with_shaper(ctx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measure(text: &str, _slot: cloud_ui_render::FontSlot, size: f32) -> (f32, f32) {
        (text.chars().count() as f32 * size * 0.6, size * 1.25)
    }

    fn editable_combo() -> ComboBox {
        let mut style = ComboBoxStyle::default();
        style.button.editable = true;
        ComboBox::new("combo", vec!["甲".to_owned(), "乙".to_owned()], style)
    }

    #[test]
    fn selected_text_falls_back_to_the_placeholder() {
        let mut combo = ComboBox::new(
            "combo",
            vec!["甲".to_owned(), "乙".to_owned()],
            ComboBoxStyle::default(),
        );
        combo.set_placeholder("请选择");
        assert_eq!(combo.selected_text(), "请选择");
        combo.set_selected(Some(1));
        assert_eq!(combo.selected_text(), "乙");
        combo.set_selected(Some(9));
        assert_eq!(combo.selected(), None);
    }

    #[test]
    fn view_draws_the_button_with_the_selected_text() {
        let mut combo = ComboBox::new(
            "combo",
            vec!["甲".to_owned(), "乙".to_owned()],
            ComboBoxStyle::default(),
        );
        combo.set_selected(Some(1));
        let mut view = View::new(300.0, 80.0);
        combo.view(&mut view);
        let document = view.build(measure);
        assert_eq!(document.regions[0].name, "combo");
        assert_eq!(
            document.regions[0].handlers,
            [("drop_down_toggle".to_owned(), "false".to_owned())]
        );
        assert!(document.elements.iter().any(|element| matches!(
            element,
            cloud_ui_render::Element::Text { text, .. } if text == "乙"
        )));
    }

    #[test]
    fn a_disabled_combo_has_no_hit_region() {
        let mut combo = ComboBox::new("combo", vec!["甲".to_owned()], ComboBoxStyle::default());
        combo.set_enabled(false);
        let mut view = View::new(300.0, 80.0);
        combo.view(&mut view);
        let document = view.build(measure);
        assert!(document.regions.is_empty());
        let theme = combo.style().theme;
        assert!(document.elements.iter().any(|element| matches!(
            element,
            cloud_ui_render::Element::Rect { color, .. } if *color == theme.surface_alt
        )));
    }

    #[test]
    fn editing_filters_the_visible_items() {
        let items = vec![
            "apple".to_owned(),
            "banana".to_owned(),
            "apricot".to_owned(),
        ];
        let visible = visible_items(&items, "ap", false);
        assert_eq!(visible, [0, 2]);
    }

    #[test]
    fn lock_items_keeps_the_open_list_snapshot() {
        let mut combo = ComboBox::new(
            "combo",
            vec!["甲".to_owned(), "乙".to_owned()],
            ComboBoxStyle::default(),
        );
        assert!(combo.lock_items());
        combo.expanded = true;
        combo.set_items(vec!["丙".to_owned(), "丁".to_owned()]);
        let expected = vec!["丙".to_owned(), "丁".to_owned()];
        assert_eq!(combo.items(), expected.as_slice());
        assert_eq!(
            combo.shared.borrow().items,
            ["甲".to_owned(), "乙".to_owned()]
        );

        combo.set_lock_items(false);
        assert_eq!(combo.shared.borrow().items, expected);
    }

    #[test]
    fn a_locked_selection_maps_back_by_text() {
        let mut combo = ComboBox::new(
            "combo",
            vec!["甲".to_owned(), "乙".to_owned()],
            ComboBoxStyle::default(),
        );
        combo.expanded = true;
        combo.set_items(vec!["乙".to_owned(), "丙".to_owned()]);
        combo.shared.borrow_mut().pending = Some(1);
        combo.sync_pending();
        assert_eq!(combo.selected(), Some(0));
        assert_eq!(combo.take_changed(), Some(0));
        assert_eq!(combo.text(), "乙");
    }

    #[test]
    fn committed_text_can_be_free_form_or_match_an_item() {
        let mut combo = editable_combo();
        combo.editor.borrow_mut().set_text("app");
        combo.commit_text();
        assert_eq!(combo.text(), "app");
        assert_eq!(combo.selected(), None);
        assert_eq!(combo.take_text_changed().as_deref(), Some("app"));

        combo.editor.borrow_mut().set_text("乙");
        combo.commit_text();
        assert_eq!(combo.text(), "乙");
        assert_eq!(combo.selected(), Some(1));
        assert_eq!(combo.take_text_changed().as_deref(), Some("乙"));
    }

    #[test]
    fn list_metrics_follow_the_filtered_rows() {
        let items: Vec<String> = (0..10).map(|index| index.to_string()).collect();
        let style = TextListStyle {
            row_height: 20.0,
            gap: 2.0,
            content_gap: 4.0,
            ..TextListStyle::default()
        };
        let (rows, height) = list_metrics(&items, "", &style, 100.0);
        assert_eq!(rows, 10);
        assert_eq!(height, 100.0);

        let (rows, height) = list_metrics(&items[..2], "", &style, 100.0);
        assert_eq!(rows, 2);
        assert_eq!(height, 52.0);
    }

    /// `max_visible_items` 非 0 时高度只看行数：项目少就缩短，超过上限就固定这些行。
    #[test]
    fn list_metrics_cap_at_max_visible_items() {
        let items: Vec<String> = (0..10).map(|index| index.to_string()).collect();
        let style = TextListStyle {
            row_height: 30.0,
            gap: 2.0,
            content_gap: 4.0,
            max_visible_items: 3,
            ..TextListStyle::default()
        };
        // 3 行 + 2 个行距 + 边框 / 内衬（4 + 1）×2。
        assert_eq!(list_metrics(&items, "", &style, 240.0), (10, 104.0));
        assert_eq!(list_metrics(&items[..2], "", &style, 240.0), (2, 72.0));
    }

    /// 下拉列表的窗口高度要连边框一起算：少算边框会多出滚动条，滚动时
    /// `auto_item_gap_averaging` 又把可见行摊开，最后一行被挤出视口 —— 看起来像少了选项。
    #[test]
    fn list_height_fits_every_row_when_under_the_cap() {
        let style = TextListStyle {
            row_height: 30.0,
            gap: 2.0,
            content_gap: 4.0,
            ..TextListStyle::default()
        };
        let items: Vec<String> = (0..3).map(|index| index.to_string()).collect();
        let (rows, height) = list_metrics(&items, "", &style, 240.0);
        assert_eq!(rows, 3);
        let viewport = height - (style.edge() + style.content_gap) * 2.0;
        assert!(
            viewport + 0.01 >= style.content_height(rows),
            "视口 {viewport} 装不下 {rows} 行（列表高 {height}）"
        );
    }

    #[test]
    fn list_layout_height_keeps_all_rows_when_window_rounds_smaller() {
        let style = TextListStyle {
            width: Some(260.0),
            height: Some(104.0),
            auto_height: false,
            row_height: 30.0,
            gap: 2.0,
            content_gap: 4.0,
            ..TextListStyle::default()
        };
        let items = [
            "仓颉五代".to_owned(),
            "声笔输入".to_owned(),
            "五笔86".to_owned(),
        ];
        let layout_height = list_layout_height(style.height, 103.2);
        let mut measure = |text: &str, _slot: cloud_ui_render::FontSlot, size: f32| {
            (text.chars().count() as f32 * size * 0.6, size * 1.25)
        };
        let mut style = style;
        style.height = Some(layout_height);
        let list = cloud_ui_render::build_text_list(
            &style,
            &items,
            &[0, 1, 2],
            Some(0),
            None,
            0.0,
            0.0,
            (0.0, 0.0, 260.0, layout_height),
            "combo",
            &mut measure,
        );
        assert!(!list.scrollbar_visible(), "三行应完整装下，不出滚动条");
        assert!(list.rows.iter().all(|row| list.row_view_top(row).is_some()));
    }

    #[test]
    fn wheel_scrolls_three_rows_per_notch() {
        let shared = Shared {
            items: (0..10).map(|index| index.to_string()).collect(),
            ..Shared::default()
        };
        let style = TextListStyle {
            row_height: 20.0,
            gap: 2.0,
            content_gap: 4.0,
            ..TextListStyle::default()
        };
        let scroll = ScrollHandle::new(0.0);
        scroll_by(&shared, &style, 100.0, &scroll, -1.0);
        assert_eq!(scroll.get(), 66.0);
        scroll_by(&shared, &style, 100.0, &scroll, 1.0);
        assert_eq!(scroll.get(), 0.0);
    }
}
