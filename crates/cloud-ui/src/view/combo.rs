//! 下拉选择：下拉式按钮 + 辅助列表窗口（内置文本列表）。
//!
//! 用法：
//!
//! ```ignore
//! // 状态
//! combo: cloud_ui::ComboBox,
//!
//! // update：把主窗口事件交给它（处理展开 / 收起 / 移动跟随 / 取回选择）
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
//! 列表窗口是普通独立窗口（`Context::open_window`），点行 / Esc / 点回主窗口都会收起；
//! 收起后主窗口重新拿到焦点，`handle` 把选择写回 `ComboBox`。

use std::cell::RefCell;
use std::rc::Rc;

use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::{
    SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
};

use cloud_ui_core::NodeId;
use cloudime_render::{Document, ScrollHandle, TextListStyle};

use crate::app::{AppEvent, Application, Context, Decorations, WindowId, WindowOptions};
use crate::monitor;
use crate::render_settings::RenderSettings;
use crate::view::{DropDownButtonStyle, TextListState, Theme, View};

/// 下拉按钮与列表窗口的样式。
#[derive(Debug, Clone)]
pub struct ComboBoxStyle {
    /// 按钮外观；`text` / `expanded` 由 [`ComboBox`] 每次绘制时覆盖。
    pub button: DropDownButtonStyle,
    /// 列表里的文本样式；`width` / `height` / `auto_height` 由 [`ComboBox`] 覆盖。
    pub list: TextListStyle,
    /// 列表窗口背景（列表 `fill` 为 `None` 时用它）。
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

/// 与列表窗口共享的选择结果。
#[derive(Default)]
struct Shared {
    pending: Option<usize>,
}

/// 一个可复用的下拉选择框。
pub struct ComboBox {
    name: String,
    items: Vec<String>,
    selected: Option<usize>,
    placeholder: String,
    expanded: bool,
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
        Self {
            name: name.into(),
            items,
            selected: None,
            placeholder: String::new(),
            expanded: false,
            style,
            scroll: ScrollHandle::new(0.0),
            window: None,
            shared: Rc::new(RefCell::new(Shared::default())),
            changed: None,
            button_rect: None,
            list_height: 0.0,
            margin: 0,
        }
    }

    /// 未选中时按钮上显示的文字。
    pub fn set_placeholder(&mut self, text: impl Into<String>) {
        self.placeholder = text.into();
    }

    /// 选项（改了之后下次展开生效）。
    pub fn set_items(&mut self, items: Vec<String>) {
        self.items = items;
        if self.selected.is_some_and(|index| index >= self.items.len()) {
            self.selected = None;
        }
    }

    pub fn items(&self) -> &[String] {
        &self.items
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    pub fn set_selected(&mut self, index: Option<usize>) {
        self.selected = index.filter(|index| *index < self.items.len());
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
        style.text = self.selected_text().to_owned();
        style.expanded = self.expanded;
        view.drop_down_button(self.name.clone(), style)
    }

    /// 处理主窗口事件：展开 / 收起、跟随主窗口移动、焦点回来时取回选择。
    pub fn handle(&mut self, ctx: &Context, event: &AppEvent) {
        self.sync_closed();
        match event {
            AppEvent::DropDownButtonChanged { name, expanded } if *name == self.name => {
                if *expanded {
                    self.open(ctx);
                } else {
                    self.close();
                }
            }
            AppEvent::Moved => self.on_moved(ctx),
            AppEvent::Focused(true) if self.window.is_some() => {
                self.take_pending();
                self.close();
            }
            _ => {}
        }
    }

    /// 用户选了新的一项时返回它（只返回一次）。
    pub fn take_changed(&mut self) -> Option<usize> {
        self.changed.take()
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

    /// 列表窗口已经自己关掉时，把状态收回来。
    fn sync_closed(&mut self) {
        let Some(window) = self.window else {
            return;
        };
        if !window.is_open() {
            self.window = None;
            self.expanded = false;
            self.take_pending();
        }
    }

    fn take_pending(&mut self) {
        if let Some(index) = self.shared.borrow_mut().pending.take() {
            self.selected = Some(index);
            self.changed = Some(index);
        }
    }

    fn close(&mut self) {
        self.take_pending();
        if let Some(window) = self.window.take() {
            window.close();
        }
        self.expanded = false;
    }

    fn open(&mut self, ctx: &Context) {
        if self.window.is_some() || self.items.is_empty() {
            return;
        }
        let Some(rect) = ctx.region_screen_rect(&self.name) else {
            return;
        };
        let scale = ctx.dpi() as f32 / 96.0;
        let width = rect.2 as f32 / scale;
        let content = self.items.len() as f32 * self.style.list.row_height
            + (self.items.len().saturating_sub(1)) as f32 * self.style.list.gap
            + self.style.list.content_gap * 2.0;
        let height = content
            .min(self.style.max_list_height)
            .max(self.style.list.row_height + self.style.list.content_gap * 2.0);
        self.list_height = height;
        self.scroll_to_selected(height);
        self.shared.borrow_mut().pending = None;
        self.changed = None;

        let mut list_style = self.style.list;
        list_style.width = Some(width);
        list_style.height = Some(height);
        list_style.auto_height = false;

        let list = ComboList {
            name: self.name.clone(),
            items: self.items.clone(),
            shared: Rc::clone(&self.shared),
            style: list_style,
            theme: self.style.theme,
            scroll: self.scroll.clone(),
            selected: self.selected,
            pointer: None,
        };
        let options = WindowOptions {
            title: self.name.clone(),
            size: (width, height),
            decorations: Decorations::None,
            top_most: true,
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

    fn scroll_to_selected(&self, list_height: f32) {
        let Some(index) = self.selected else {
            return;
        };
        let row = self.style.list.row_height + self.style.list.gap;
        let content = self.items.len() as f32 * self.style.list.row_height
            + self.items.len().saturating_sub(1) as f32 * self.style.list.gap
            + self.style.list.content_gap * 2.0;
        let max = (content - list_height).max(0.0);
        self.scroll.set((index as f32 * row).clamp(0.0, max));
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

/// 列表窗口里的应用。
struct ComboList {
    name: String,
    items: Vec<String>,
    shared: Rc<RefCell<Shared>>,
    style: TextListStyle,
    theme: Theme,
    scroll: ScrollHandle,
    selected: Option<usize>,
    pointer: Option<(f32, f32)>,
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
                        ctx.close();
                    }
                }
                AppEvent::Key { vk, pressed: true } if *vk == VK_ESCAPE.0 as u32 => ctx.close(),
                AppEvent::Focused(false) => ctx.close(),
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
        let state = TextListState {
            selected: self.selected,
            scroll: self.scroll.clone(),
            h_scroll: ScrollHandle::new(0.0),
        };
        view.text_list(self.name.clone(), &self.items, "", false, style, state);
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
}
