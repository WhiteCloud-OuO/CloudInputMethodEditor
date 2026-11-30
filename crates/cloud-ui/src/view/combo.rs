//! 下拉选择：下拉式按钮 + 辅助列表窗口（内置文本列表）。
//!
//! 用法：
//!
//! ```ignore
//! // 状态
//! combo: cloud_ui::ComboBox,
//!
//! // update：每帧先 sync（吸收列表窗口的选择），再把主窗口事件交给它
//! self.combo.sync();
//! for event in ctx.events() {
//!     self.combo.handle(ctx, event);
//! }
//! if let Some(index) = self.combo.take_changed() {
//!     // 用户选了新的一项
//! }
//!
//! // view
//! self.combo.view(&mut view);
//! ```
//!
//! 列表窗口是普通独立窗口（`Context::open_window`）且 `no_activate`：展开时不抢键盘焦点，
//! 可编辑 combo 能一边输入一边过滤；点行 / Esc / 点回主窗口 / 主窗口失去焦点都会收起。

use std::cell::RefCell;
use std::rc::Rc;

use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetWindowRect, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
};

use cloud_ui_core::NodeId;
use cloudime_render::{Document, ScrollHandle, TextListStyle, visible_items};

use crate::app::{AppEvent, Application, Context, Decorations, WindowId, WindowOptions};
use crate::monitor;
use crate::render_settings::RenderSettings;
use crate::view::{DropDownButtonStyle, TextListState, Theme, View};

/// 下拉按钮与列表窗口的样式。
#[derive(Debug, Clone)]
pub struct ComboBoxStyle {
    /// 按钮外观；`text` / `expanded` / `editable` 由 [`ComboBox`] 每次绘制时覆盖。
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
            theme: Theme::dark(),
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
}

/// 一个可复用的下拉选择框。
pub struct ComboBox {
    name: String,
    items: Vec<String>,
    selected: Option<usize>,
    placeholder: String,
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
    button_rect: Option<(i32, i32, i32, i32)>,
    list_height: f32,
    margin: i32,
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
            button_rect: None,
            list_height: 0.0,
            margin: 0,
        }
    }

    /// 禁用后按钮变灰、不响应点击；已展开的列表会收起。
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.close();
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
        {
            let mut shared = self.shared.borrow_mut();
            shared.selected = self.selected;
            if !locked {
                shared.items = self.items.clone();
            }
        }
        if !locked {
            self.refresh();
        }
    }

    /// 展开期间是否锁住列表：缺省 `true`。改成 `false` 时如果列表正开着，会立刻同步当前 `items`。
    pub fn set_lock_items(&mut self, lock: bool) {
        self.lock_items = lock;
        if !lock && self.expanded {
            self.shared.borrow_mut().items = self.items.clone();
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

    /// 外部选中一项；可编辑模式会清掉过滤串，让按钮显示整项文字。
    pub fn set_selected(&mut self, index: Option<usize>) {
        self.selected = index.filter(|index| *index < self.items.len());
        self.query.clear();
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

    pub fn style(&self) -> &ComboBoxStyle {
        &self.style
    }

    pub fn style_mut(&mut self) -> &mut ComboBoxStyle {
        &mut self.style
    }

    /// 把下拉按钮画进 `view`；名字就是 `ComboBox::new` 的 `name`。
    pub fn view(&self, view: &mut View) -> NodeId {
        let mut style = self.style.button.clone();
        style.editable = self.style.button.editable && self.enabled;
        style.expanded = self.expanded;
        style.text = if style.editable && !self.query.is_empty() {
            self.query.clone()
        } else {
            self.selected_text().to_owned()
        };
        if !self.enabled {
            style.background = self.style.theme.surface_alt;
            style.text_color = self.style.theme.muted;
            style.chevron_color = self.style.theme.muted;
        }
        view.drop_down_button(self.name.clone(), style)
    }

    /// 每帧调用：吸收列表窗口已写回的选择、清理已关闭的列表。
    pub fn sync(&mut self) {
        self.sync_pending();
    }

    /// 处理主窗口事件：展开 / 收起、输入过滤、跟随移动、点回主窗口收起。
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
                    self.close();
                }
            }
            AppEvent::TextChanged { name, text } if self.editable_name(name) => {
                self.on_text(ctx, text);
            }
            AppEvent::TextKey { name, vk, .. }
                if self.editable_name(name) && *vk == VK_ESCAPE.0 as u32 =>
            {
                self.close();
            }
            AppEvent::Moved => self.on_moved(ctx),
            AppEvent::MouseWheel { delta } if self.window.is_some() && self.cursor_in_list() => {
                self.scroll_list(*delta)
            }
            AppEvent::Key { vk, pressed: true }
                if self.window.is_some() && *vk == VK_ESCAPE.0 as u32 =>
            {
                self.close()
            }
            AppEvent::MouseButton { pressed: true, .. }
                if self.window.is_some() && !self.cursor_in_button(ctx) =>
            {
                self.close()
            }
            AppEvent::Focused(false) if self.window.is_some() => self.close(),
            _ => {}
        }
    }

    /// 用户选了新的一项时返回它（只返回一次）。
    pub fn take_changed(&mut self) -> Option<usize> {
        self.changed.take()
    }

    fn editable_name(&self, name: &str) -> bool {
        self.style.button.editable && name == format!("{}/edit", self.name)
    }

    fn on_text(&mut self, ctx: &Context, text: &str) {
        if text == self.query {
            return;
        }
        self.query = text.to_owned();
        self.selected = None;
        {
            let mut shared = self.shared.borrow_mut();
            shared.query = self.query.clone();
            shared.selected = None;
        }
        self.refresh();
        if !self.expanded {
            self.open(ctx);
        }
    }

    fn sync_pending(&mut self) {
        let had_pending = self.shared.borrow().pending.is_some();
        self.take_pending();
        if had_pending {
            if let Some(window) = self.window.take() {
                window.close();
            }
            self.expanded = false;
            return;
        }
        if let Some(window) = self.window
            && !window.is_open()
        {
            self.window = None;
            self.expanded = false;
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
        // 展开期间锁住快照时，外部 items 可能已经变了：优先用原下标，其次按文字找新下标。
        let selected = pending.and_then(|index| {
            let text = text.as_ref()?;
            if self.items.get(index) == Some(text) {
                Some(index)
            } else {
                self.items.iter().position(|item| item == text)
            }
        });
        self.selected = selected;
        self.changed = selected;
        self.query.clear();
        let mut shared = self.shared.borrow_mut();
        shared.selected = selected;
        shared.query.clear();
    }

    fn close(&mut self) {
        self.take_pending();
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

    fn scroll_list(&self, delta: f32) {
        scroll_by(
            &self.shared.borrow(),
            &self.style.list,
            self.list_height,
            &self.scroll,
            delta,
        );
        self.refresh();
    }

    fn open(&mut self, ctx: &Context) {
        if self.window.is_some() || self.items.is_empty() || !self.enabled {
            return;
        }
        let Some(rect) = ctx.region_screen_rect(&self.name) else {
            return;
        };
        let scale = ctx.dpi() as f32 / 96.0;
        let width = rect.2 as f32 / scale;
        let visible = visible_items(&self.items, &self.query, false);
        let rows = visible.len().max(1);
        let content = rows as f32 * self.style.list.row_height
            + (rows.saturating_sub(1)) as f32 * self.style.list.gap
            + self.style.list.content_gap * 2.0;
        let height = content
            .min(self.style.max_list_height)
            .max(self.style.list.row_height + self.style.list.content_gap * 2.0);
        self.list_height = height;
        self.scroll_to_selected(height, &visible);
        self.changed = None;
        {
            let mut shared = self.shared.borrow_mut();
            shared.items = self.items.clone();
            shared.query = self.query.clone();
            shared.selected = self.selected;
            shared.pending = None;
        }

        let mut list_style = self.style.list;
        list_style.width = Some(width);
        list_style.height = Some(height);
        list_style.auto_height = false;

        let list = ComboList {
            name: self.name.clone(),
            owner: ctx.hwnd(),
            shared: Rc::clone(&self.shared),
            style: list_style,
            theme: self.style.theme,
            scroll: self.scroll.clone(),
            pointer: None,
        };
        let options = WindowOptions {
            title: self.name.clone(),
            size: (width, height),
            decorations: Decorations::None,
            top_most: true,
            no_activate: true,
            movable: false,
            shadow: true,
            corner_radius: self.style.list.radius,
            render_settings: self.style.render_settings.clone(),
            ..WindowOptions::default()
        };
        let Some(window) = ctx.open_window(options, list) else {
            return;
        };
        self.window = Some(window);
        self.expanded = true;
        self.margin = ctx.shadow_margin();
        self.button_rect = Some(rect);
        self.place(ctx);
    }

    fn scroll_to_selected(&self, list_height: f32, visible: &[usize]) {
        let Some(index) = self.selected else {
            return;
        };
        let Some(position) = visible.iter().position(|item| *item == index) else {
            return;
        };
        let row = self.style.list.row_height + self.style.list.gap;
        let content = visible.len() as f32 * self.style.list.row_height
            + visible.len().saturating_sub(1) as f32 * self.style.list.gap
            + self.style.list.content_gap * 2.0;
        let max = (content - list_height).max(0.0);
        self.scroll.set((position as f32 * row).clamp(0.0, max));
    }

    /// 把列表窗口放到按钮下方；下方放不下就翻到上方，再不行夹进工作区。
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
        let content_height = (self.list_height * scale).round() as i32;
        let window_width = rect.2 + margin * 2;
        let window_height = content_height + margin * 2;
        let gap = (6.0 * scale).round() as i32;

        let below = rect.1 + rect.3 + gap - margin;
        let above = rect.1 - content_height - gap - margin;
        let y = if below + window_height <= work.bottom {
            below
        } else if above >= work.top {
            above
        } else {
            (work.bottom - window_height).max(work.top)
        };
        let x = (rect.0 - margin).clamp(work.left, (work.right - window_width).max(work.left));

        let hwnd = HWND(window.raw() as *mut _);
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

/// 按滚轮格数（`delta`，120 = 1 格）滚动列表，一格 3 行。
fn scroll_by(
    shared: &Shared,
    style: &TextListStyle,
    viewport: f32,
    scroll: &ScrollHandle,
    delta: f32,
) {
    let rows = visible_items(&shared.items, &shared.query, false).len();
    let content = rows as f32 * style.row_height
        + rows.saturating_sub(1) as f32 * style.gap
        + style.content_gap * 2.0;
    let max = (content - viewport).max(0.0);
    let step = (style.row_height + style.gap).max(1.0) * 3.0;
    scroll.set((scroll.get() - delta * step).clamp(0.0, max));
}

/// 列表窗口里的应用。
struct ComboList {
    name: String,
    owner: HWND,
    shared: Rc<RefCell<Shared>>,
    style: TextListStyle,
    theme: Theme,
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
        let mut view = View::new(width, height);
        view.background(self.style.fill.unwrap_or(self.theme.background));
        if let Some((x, y)) = self.pointer {
            view.pointer(x, y);
        }
        let mut style = self.style;
        style.width = Some(width);
        style.height = Some(height);
        style.auto_height = false;
        let shared = self.shared.borrow();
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
        view.build(|text, slot, size| ctx.measure_text(text, slot, size))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measure(text: &str, _slot: cloudime_render::FontSlot, size: f32) -> (f32, f32) {
        (text.chars().count() as f32 * size * 0.6, size * 1.25)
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
            cloudime_render::Element::Text { text, .. } if text == "乙"
        )));
    }

    #[test]
    fn a_disabled_combo_uses_the_muted_colors() {
        let mut combo = ComboBox::new("combo", vec!["甲".to_owned()], ComboBoxStyle::default());
        combo.set_enabled(false);
        let mut view = View::new(300.0, 80.0);
        combo.view(&mut view);
        let document = view.build(measure);
        let theme = combo.style().theme;
        assert!(document.elements.iter().any(|element| matches!(
            element,
            cloudime_render::Element::Rect { color, .. } if *color == theme.surface_alt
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
        combo.sync();
        assert_eq!(combo.selected(), Some(0));
        assert_eq!(combo.take_changed(), Some(0));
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
