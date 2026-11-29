//! `cloud-ui` 的最小独立窗口示例：普通 Win32 窗口、消息循环、Document 渲染。
//!
//! release 编成 GUI 子系统，避免独立应用弹控制台；debug 保留控制台看 `tracing` 警告。
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use cloud_ui::{
    AppEvent, Application, CLOSE_ACTION, Context, Decorations, ListBoxState, ListItem,
    MAXIMIZE_ACTION, MINIMIZE_ACTION, MessageDialog, ScrollablePageState, StackStyle,
    TextInputDialog, TextListDialog, TextListState, Theme, TrayEvent, TrayMenuItem, TrayOptions,
    View, WindowId, WindowMask, WindowOptions, run_native,
};
use cloudime_render::Document;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::UI::WindowsAndMessaging::{
    SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
};

const LIST_ROWS: usize = 5;
/// 下拉列表辅助窗口与按钮之间的垂直间隔（物理像素）。
const LIST_POPUP_GAP: i32 = 8;
const LIST_HEIGHT: f32 = 170.0;
const LOG_ROWS: usize = 12;
const LOG_HEIGHT: f32 = 110.0;
const TEXT_LIST: [&str; 8] = [
    "张伟",
    "张伟明",
    "李娜",
    "王芳",
    "Alice",
    "alphabet",
    "欧阳娜娜",
    "这是一个特别特别长的人名用字测试文本，用来看截断省略号或底部水平滚动条",
];

#[derive(Default)]
struct Demo {
    clicks: u32,
    pointer: Option<(f32, f32)>,
    typed: String,
    notes: String,
    /// 列表状态建一次、每帧 `clone()`：滚动偏移在共享句柄里，由窗口壳直接写。
    log: ListBoxState,
    list: ListBoxState,
    page: ScrollablePageState,
    /// 多行编辑框是否自动换行；`false` 时底部出水平滚动条。
    wrap_notes: bool,
    light: bool,
    masked: bool,
    dialog_result: Option<u8>,
    list_dialog_result: Option<i32>,
    /// 最近一次双击的区域名（文本列表行是 `名字#原下标`）。
    double_click: Option<String>,
    /// 单选按钮组当前选中的下标（0 / 1 / 2）。
    radio_choice: usize,
    /// 第二组单选按钮当前选中的下标。
    radio_choice2: usize,
    /// 最近一次单选按钮状态改变。
    radio_event: Option<String>,
    /// 第二组最近一次状态改变。
    radio_event2: Option<String>,
    /// 第一个复选框是否选中。
    check_a: bool,
    /// 第二个复选框是否选中（初始选中）。
    check_b: bool,
    /// 最近一次复选框状态改变。
    check_event: Option<String>,
    /// 第一个开关是否打开。
    switch_a: bool,
    /// 第二个开关是否打开（初始打开）。
    switch_b: bool,
    /// 最近一次开关状态改变。
    switch_event: Option<String>,
    /// 数值滑轨当前值。
    slide_value: i64,
    /// 下拉按钮的文本（标签和 windowless edit 共用）。
    dropdown_text: String,
    /// 标签模式下拉按钮的展开状态。
    dropdown_expanded: bool,
    /// 编辑模式下拉按钮的展开状态。
    dropdown_expanded_edit: bool,
    /// 辅助窗口里点中的文本；主窗口下一帧取走并写进下拉按钮。
    list_selection: Rc<RefCell<Option<String>>>,
    /// 文本列表辅助窗口是否已经打开。
    list_open: Rc<Cell<bool>>,
    /// 当前文本列表辅助窗口；收起下拉按钮时关掉它。
    list_window: Option<WindowId>,
    /// 列表窗口锚定的下拉按钮名。
    list_anchor: Option<String>,
    /// 当前主题是否浅色；辅助窗口共享它来跟着一起换色。
    light_flag: Rc<Cell<bool>>,
}

impl Demo {
    /// 带一段长文本的初始状态：多行编辑框一打开就能看到水平滚动条。
    fn new() -> Self {
        Self {
            notes: "第一行：普通内容\n第二行：这是一段特别特别长的文本，用来验证多行编辑框底部的水平滚动条；拖动或滚轮都能滚动。\n第三行\n第四行\n第五行\n第六行\n第七行\n第八行\n第九行：结尾。".to_owned(),
            check_b: true,
            switch_b: true,
            slide_value: 50,
            dropdown_text: "下拉式按钮".to_owned(),
            ..Self::default()
        }
    }

    fn theme(&self) -> Theme {
        if self.light {
            Theme::light()
        } else {
            Theme::dark()
        }
    }

    /// 打开文本列表辅助窗口；同一时间只开一个，位置锚定在下拉按钮下方。
    fn open_list_window(&mut self, ctx: &Context, name: &str) {
        if self.list_open.get() {
            return;
        }
        let Some((_, _, width, _)) = ctx.region_screen_rect(name) else {
            return;
        };
        let scale = ctx.dpi() as f32 / 96.0;
        let popup_width = (width as f32 / scale).max(180.0);
        let popup_height = 260.0;
        self.list_open.set(true);
        let Some(id) = ctx.open_window(
            WindowOptions {
                title: "选择文本".to_owned(),
                size: (popup_width, popup_height),
                min_size: None,
                // 无标题栏的下拉列表；置顶才会压在分层主窗口上面，且不允许用户拖动。
                decorations: Decorations::None,
                top_most: true,
                movable: false,
                shadow: true,
                corner_radius: 8.0,
                ..WindowOptions::default()
            },
            ListPopup {
                selection: self.list_selection.clone(),
                open: self.list_open.clone(),
                main_hwnd: ctx.hwnd(),
                light: self.light_flag.clone(),
                pointer: None,
                state: TextListState::default(),
            },
        ) else {
            self.list_open.set(false);
            return;
        };
        self.list_window = Some(id);
        self.list_anchor = Some(name.to_owned());
        self.position_list_window(ctx, name);
    }

    /// 把辅助窗口重新锚定到下拉按钮下方。
    fn position_list_window(&self, ctx: &Context, name: &str) {
        let Some(id) = self.list_window else {
            return;
        };
        let Some((left, top, _width, height)) = ctx.region_screen_rect(name) else {
            return;
        };
        let margin = ctx.shadow_margin();
        unsafe {
            let _ = SetWindowPos(
                HWND(id.raw() as _),
                None,
                left - margin,
                top + height + LIST_POPUP_GAP - margin,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    /// 收起下拉按钮时关掉文本列表辅助窗口。
    fn close_list_window(&mut self) {
        if let Some(id) = self.list_window.take() {
            id.close();
        }
        self.list_anchor = None;
        self.list_open.set(false);
    }
}

impl Application for Demo {
    fn update(&mut self, ctx: &mut Context) {
        for event in ctx.events() {
            match event {
                AppEvent::MouseMoved { x, y } => self.pointer = Some((*x, *y)),
                AppEvent::MouseLeft => self.pointer = None,
                AppEvent::Moved => {
                    if let Some(name) = self.list_anchor.clone() {
                        self.position_list_window(ctx, &name);
                    }
                }
                AppEvent::RegionDoubleClicked(name) => self.double_click = Some(name.clone()),
                AppEvent::RegionClicked(name) if name == "click" => self.clicks += 1,
                AppEvent::RegionClicked(name) if name == "theme" => {
                    self.light = !self.light;
                    self.light_flag.set(self.light);
                    if let Some(id) = self.list_window {
                        unsafe {
                            let _ = InvalidateRect(Some(HWND(id.raw() as _)), None, false);
                        }
                    }
                }
                AppEvent::RegionClicked(name) if name == "mask" => self.masked = !self.masked,
                AppEvent::RadioButtonChanged {
                    name,
                    group: _,
                    value,
                } if *value => {
                    if let Some(index) = name
                        .strip_prefix("radio-")
                        .and_then(|index| index.parse::<usize>().ok())
                    {
                        self.radio_choice = index;
                        self.radio_event = Some(format!("{name} → 选中"));
                    } else if let Some(index) = name
                        .strip_prefix("radio2-")
                        .and_then(|index| index.parse::<usize>().ok())
                    {
                        self.radio_choice2 = index;
                        self.radio_event2 = Some(format!("{name} → 选中"));
                    }
                }
                AppEvent::CheckBoxChanged { name, value } => {
                    match name.as_str() {
                        "check-a" => self.check_a = *value,
                        "check-b" => self.check_b = *value,
                        _ => {}
                    }
                    self.check_event = Some(format!("{name} → {value}"));
                }
                AppEvent::SwitchChanged { name, value } => {
                    match name.as_str() {
                        "switch-a" => self.switch_a = *value,
                        "switch-b" => self.switch_b = *value,
                        _ => {}
                    }
                    self.switch_event = Some(format!("{name} → {value}"));
                }
                AppEvent::SlideRailChanged { value, .. } => self.slide_value = *value,
                AppEvent::DropDownButtonChanged { name, expanded } => {
                    match name.as_str() {
                        "dropdown-label" => self.dropdown_expanded = *expanded,
                        "dropdown-edit" => self.dropdown_expanded_edit = *expanded,
                        _ => {}
                    }
                    if *expanded {
                        self.open_list_window(ctx, name);
                    } else {
                        self.close_list_window();
                    }
                }
                AppEvent::RegionClicked(name) if name == "notes_wrap" => {
                    self.wrap_notes = !self.wrap_notes
                }
                AppEvent::RegionClicked(name) if name == "dialog" => {
                    let mut dialog = MessageDialog::new(
                        "消息对话框",
                        "这是一个同步消息对话框。\n点下面任意一个按钮返回下标。",
                        "warning",
                        &["确定", "取消"],
                    );
                    // 对话框是类：属性在 `show` 之前改才有效。
                    dialog.style.text_size = Some(15.0);
                    self.dialog_result = Some(dialog.show());
                }
                AppEvent::RegionClicked(name) if name == "list_dialog" => {
                    let dialog = TextListDialog::new(
                        "选择一项",
                        "请选择列表中的一项；确定返回选中项下标，取消返回 -1。",
                        TEXT_LIST.iter().copied(),
                    );
                    self.list_dialog_result = Some(dialog.show());
                }
                AppEvent::RegionClicked(name) if name == "text_input" => {
                    let dialog = TextInputDialog::new(
                        "单行文本输入",
                        "请输入一行文本；确定返回内容，取消返回默认值。",
                        false,
                        "默认\n文本",
                    );
                    self.typed = dialog.show();
                }
                AppEvent::RegionClicked(name) if name == "text_box_input" => {
                    let dialog = TextInputDialog::new(
                        "多行文本输入",
                        "可以输入多行；确定返回内容，取消返回默认值。",
                        true,
                        "第一行\n第二行",
                    );
                    self.notes = dialog.show();
                }
                AppEvent::RegionClicked(name) if name == "open" => {
                    let _ = ctx.open_window(
                        WindowOptions {
                            title: "Cloud UI 子窗口".to_owned(),
                            size: (440.0, 300.0),
                            min_size: Some((360.0, 220.0)),
                            decorations: Decorations::None,
                            top_most: false,
                            shadow: true,
                            corner_radius: 12.0,
                            caption_height: Some(36.0),
                            ..WindowOptions::default()
                        },
                        Child::default(),
                    );
                }
                AppEvent::RegionClicked(name) if name == "hide" => ctx.hide(),
                AppEvent::Tray(event) => match event {
                    TrayEvent::LeftClick | TrayEvent::DoubleClick => ctx.show(),
                    TrayEvent::RightClick => {}
                    TrayEvent::Menu(id) => match id.as_str() {
                        "show" => ctx.show(),
                        "hide" => ctx.hide(),
                        "quit" => ctx.close(),
                        _ => {}
                    },
                },
                AppEvent::RegionClicked(name) if name == MINIMIZE_ACTION => ctx.minimize(),
                AppEvent::RegionClicked(name) if name == MAXIMIZE_ACTION => ctx.toggle_maximize(),
                AppEvent::RegionClicked(name) if name == CLOSE_ACTION => ctx.close(),
                AppEvent::RegionClicked(name) => {
                    if let Some(index) = name.strip_prefix("row-")
                        && let Ok(index) = index.parse::<usize>()
                    {
                        self.list.selected = Some(index);
                    }
                }
                AppEvent::TextChanged { name, text } if name == "input" => {
                    self.typed = text.clone();
                }
                AppEvent::TextChanged { name, text } if name == "notes" => {
                    self.notes = text.clone();
                }
                AppEvent::TextChanged { name, text } if name == "dropdown-edit/edit" => {
                    self.dropdown_text = text.clone();
                }
                AppEvent::Text(text) => self.typed.push_str(text),
                AppEvent::Key { vk, pressed: true } | AppEvent::TextKey { vk, .. }
                    if *vk == 0x1B =>
                {
                    ctx.close()
                }
                _ => {}
            }
        }
        if let Some(text) = self.list_selection.borrow_mut().take() {
            self.list_window = None;
            self.list_anchor = None;
            self.dropdown_text = text;
            self.dropdown_expanded = false;
            self.dropdown_expanded_edit = false;
        }
        ctx.set_mask(self.masked.then(|| WindowMask::dim(0.35)));
    }

    fn view(&mut self, ctx: &Context) -> Document {
        let (width, height) = ctx.size();
        let theme = self.theme();
        let items: Vec<ListItem> = (0..LIST_ROWS)
            .map(|index| {
                let title = if index == 2 {
                    "第 3 项 · 这是一个特别长的标题，用来看列表盒底部的水平滚动条；再补一段文字把宽度撑到超过视口，确保横向滚动条出现。".to_owned()
                } else {
                    format!("第 {} 项", index + 1)
                };
                ListItem::new(title)
                    .detail(format!("detail {index}"))
                    .action(format!("row-{index}"))
            })
            .collect();
        let list_style = theme.list_box(LIST_HEIGHT);
        let log_items: Vec<ListItem> = (0..LOG_ROWS)
            .map(|index| ListItem::new(format!("日志行 {} · 用于验证滚轮", index + 1)))
            .collect();
        let selected = self.list.selected;
        let log_state = self.log.clone();
        let list_state = self.list.clone();
        let page_state = self.page.clone();
        let wrap_notes = self.wrap_notes;
        let double_click = self.double_click.clone();
        let pointer = self.pointer;
        let typed = self.typed.clone();
        let notes = self.notes.clone();
        let masked = self.masked;
        let clicks = self.clicks;
        let light = self.light;
        let dpi = ctx.dpi();
        let maximized = ctx.is_maximized();

        let mut view = View::new(width, height);
        view.set_dpi(dpi);
        if let Some((x, y)) = pointer {
            view.pointer(x, y);
        }
        let radius = if maximized { 0.0 } else { 12.0 };
        view.background_rounded(theme.background, radius);
        view.title_bar("Cloud UI 独立窗口", theme.title_bar(), maximized);
        view.column(StackStyle::padded(10.0, 24.0), |ui| {
            ui.row(StackStyle::gap(16.0), |row| {
                row.label(
                    format!("DPI {dpi} · 客户区 {width:.0} × {height:.0} 点"),
                    theme.muted(),
                );
                row.flex_spacer();
                row.label(
                    self.dialog_result.map_or_else(
                        || "对话框结果：—".to_owned(),
                        |result| format!("对话框结果：{result}"),
                    ),
                    theme.muted(),
                );
                row.label("Esc 关闭窗口", theme.muted());
                row.button("text_input", "单行", theme.button());
                row.button("text_box_input", "多行", theme.button());
                row.button("theme", if light { "深色" } else { "浅色" }, theme.button());
            });
            ui.spacer(0.0, 6.0);
            ui.text_edit("input", typed.clone(), theme.text_edit());
            ui.row(StackStyle::gap(12.0), |row| {
                row.label(format!("输入：{typed}"), theme.muted());
                row.label(
                    double_click
                        .as_deref()
                        .map_or_else(|| "双击：—".to_owned(), |name| format!("双击：{name}")),
                    theme.muted(),
                );
                row.flex_spacer();
                row.button(
                    "notes_wrap",
                    if wrap_notes {
                        "多行：横向"
                    } else {
                        "多行：换行"
                    },
                    theme.button(),
                );
            });
            ui.spacer(0.0, 6.0);
            ui.row(StackStyle::gap(12.0), |row| {
                row.label("单选按钮：", theme.muted());
                for (index, label) in ["A", "B", "C"].iter().enumerate() {
                    let mut style = theme.radio_button();
                    style.group = "demo".to_owned();
                    style.index = index as u64;
                    style.value = self.radio_choice == index;
                    row.radio_button(format!("radio-{index}"), style);
                    row.label(*label, theme.label());
                }
                let selected = row.radio_group_get_value("demo");
                row.label(format!("true 序号：{selected}"), theme.muted());
                row.label(
                    self.radio_event.as_deref().map_or_else(
                        || "最近改变：—".to_owned(),
                        |event| format!("最近改变：{event}"),
                    ),
                    theme.muted(),
                );
            });
            ui.row(StackStyle::gap(12.0), |row| {
                row.label("单选按钮 2：", theme.muted());
                for (index, label) in ["A", "B", "C"].iter().enumerate() {
                    let mut style = theme.radio_button();
                    style.group = "demo2".to_owned();
                    style.index = index as u64;
                    style.value = self.radio_choice2 == index;
                    row.radio_button(format!("radio2-{index}"), style);
                    row.label(*label, theme.label());
                }
                let selected = row.radio_group_get_value("demo2");
                row.label(format!("true 序号：{selected}"), theme.muted());
                row.label(
                    self.radio_event2.as_deref().map_or_else(
                        || "最近改变：—".to_owned(),
                        |event| format!("最近改变：{event}"),
                    ),
                    theme.muted(),
                );
            });
            ui.row(StackStyle::gap(12.0), |row| {
                row.label("复选框：", theme.muted());
                let mut style = theme.check_box();
                style.value = self.check_a;
                row.check_box("check-a", style);
                row.label("A", theme.label());
                let mut style = theme.check_box();
                style.value = self.check_b;
                row.check_box("check-b", style);
                row.label("B（初始选中）", theme.label());
                row.label(
                    self.check_event.as_deref().map_or_else(
                        || "最近改变：—".to_owned(),
                        |event| format!("最近改变：{event}"),
                    ),
                    theme.muted(),
                );
            });
            ui.row(StackStyle::gap(12.0), |row| {
                row.label("开关：", theme.muted());
                let mut style = theme.switch();
                style.value = self.switch_a;
                row.switch("switch-a", style);
                row.label("关", theme.label());
                let mut style = theme.switch();
                style.value = self.switch_b;
                row.switch("switch-b", style);
                row.label("开", theme.label());
                row.label(
                    self.switch_event.as_deref().map_or_else(
                        || "最近改变：—".to_owned(),
                        |event| format!("最近改变：{event}"),
                    ),
                    theme.muted(),
                );
            });
            ui.row(StackStyle::gap(12.0), |row| {
                row.label("禁用态：", theme.muted());
                let mut style = theme.radio_button();
                style.group = "disabled".to_owned();
                style.index = 0;
                style.value = true;
                style.enabled = false;
                row.radio_button("disabled-radio", style);
                row.label("单选", theme.label());
                let mut style = theme.check_box();
                style.value = true;
                style.enabled = false;
                row.check_box("disabled-check", style);
                row.label("复选框", theme.label());
                let mut style = theme.switch();
                style.value = true;
                style.enabled = false;
                row.switch("disabled-switch", style);
                row.label("开关", theme.label());
            });
            ui.row(StackStyle::gap(12.0), |row| {
                row.label("数值滑轨：", theme.muted());
                let mut style = theme.numeric_slide_rail();
                style.width = 160.0;
                style.minimum = 0;
                style.maximum = 100;
                style.value = self.slide_value;
                row.numeric_slide_rail("slide-rail", style);
                row.label(format!("{} / 100", self.slide_value), theme.label());
            });
            ui.row(StackStyle::gap(12.0), |row| {
                row.label("禁用滑轨：", theme.muted());
                let mut style = theme.numeric_slide_rail();
                style.width = 160.0;
                style.minimum = 0;
                style.maximum = 100;
                style.value = 60;
                style.enabled = false;
                row.numeric_slide_rail("disabled-slide-rail", style);
                row.label("60 / 100", theme.muted());
            });
            ui.row(StackStyle::gap(12.0), |row| {
                row.label("下拉按钮：", theme.muted());
                let mut style = theme.drop_down_button();
                style.text = self.dropdown_text.clone();
                style.editable = false;
                style.expanded = self.dropdown_expanded;
                style.width = 180.0;
                row.drop_down_button("dropdown-label", style);
                let mut style = theme.drop_down_button();
                style.text = self.dropdown_text.clone();
                style.editable = true;
                style.expanded = self.dropdown_expanded_edit;
                style.width = 180.0;
                row.drop_down_button("dropdown-edit", style);
            });
            ui.spacer(0.0, 6.0);
            let mut notes_style = theme.text_box(80.0);
            notes_style.auto_line_wrap = wrap_notes;
            ui.text_box("notes", notes.clone(), notes_style);
            ui.label("日志列表（滚轮 / 拖动滚动条）：", theme.muted());
            ui.list_box("log", &log_items, theme.list_box(LOG_HEIGHT), log_state);
            ui.spacer(0.0, 10.0);
            ui.label(
                format!(
                    "列表盒（选中：{}）",
                    selected
                        .map_or_else(|| "无".to_owned(), |index| format!("第 {} 项", index + 1))
                ),
                theme.label(),
            );
            ui.list_box("list", &items, list_style, list_state);
            ui.spacer(0.0, 8.0);
            ui.label("可滚动页面（滚轮 / 拖动滚动条）：", theme.muted());
            ui.scrollable_page("page", theme.scrollable_page(110.0), page_state, |page| {
                for index in 0..10 {
                    page.label(
                        format!("可滚动行 {} · 内容会超出视口", index + 1),
                        theme.label(),
                    );
                }
            });
            ui.spacer(0.0, 8.0);
            ui.row(StackStyle::gap(16.0), |row| {
                row.button("click", format!("点我（{clicks}）"), theme.button());
                row.button("open", "打开子窗口", theme.button());
                row.button(
                    "mask",
                    if masked {
                        "关闭蒙版"
                    } else {
                        "窗口蒙版"
                    },
                    theme.button(),
                );
                row.button("dialog", "消息对话框", theme.button());
                row.button(
                    "list_dialog",
                    match self.list_dialog_result {
                        Some(index) => format!("列表对话框（{index}）"),
                        None => "列表对话框".to_owned(),
                    },
                    theme.button(),
                );
                row.button("hide", "隐藏到托盘", theme.button());
            });
        });
        view.build(|text, slot, size| ctx.measure_text(text, slot, size))
    }
}

/// 文本列表辅助窗口：点一行把文本写回主窗口的下拉按钮。
struct ListPopup {
    selection: Rc<RefCell<Option<String>>>,
    open: Rc<Cell<bool>>,
    main_hwnd: HWND,
    light: Rc<Cell<bool>>,
    pointer: Option<(f32, f32)>,
    state: TextListState,
}

impl Drop for ListPopup {
    fn drop(&mut self) {
        self.open.set(false);
    }
}

impl Application for ListPopup {
    fn update(&mut self, ctx: &mut Context) {
        for event in ctx.events() {
            match event {
                AppEvent::MouseMoved { x, y } => self.pointer = Some((*x, *y)),
                AppEvent::MouseLeft => self.pointer = None,
                AppEvent::RegionClicked(name) => {
                    if let Some(index) = name
                        .strip_prefix("popup#")
                        .and_then(|index| index.parse::<usize>().ok())
                        && let Some(text) = TEXT_LIST.get(index)
                    {
                        *self.selection.borrow_mut() = Some((*text).to_owned());
                        self.open.set(false);
                        unsafe {
                            let _ = InvalidateRect(Some(self.main_hwnd), None, false);
                        }
                        ctx.close();
                    }
                }
                _ => {}
            }
        }
    }

    fn view(&mut self, ctx: &Context) -> Document {
        let (width, height) = ctx.size();
        let theme = if self.light.get() {
            Theme::light()
        } else {
            Theme::dark()
        };
        let items: Vec<String> = TEXT_LIST.iter().map(|text| (*text).to_owned()).collect();
        let mut view = View::new(width, height);
        view.set_dpi(ctx.dpi());
        if let Some((x, y)) = self.pointer {
            view.pointer(x, y);
        }
        view.background_rounded(theme.surface, 8.0);
        view.column(StackStyle::padded(0.0, 4.0), |ui| {
            let mut style = theme.text_list();
            style.auto_height = false;
            style.height = Some((height - 8.0).max(120.0));
            style.width = Some((width - 8.0).max(120.0));
            style.show_border = false;
            ui.text_list("popup", &items, "", false, style, self.state.clone());
        });
        view.build(|text, slot, size| ctx.measure_text(text, slot, size))
    }
}

#[derive(Default)]
struct Child {
    pointer: Option<(f32, f32)>,
    text: String,
}

impl Application for Child {
    fn update(&mut self, ctx: &mut Context) {
        for event in ctx.events() {
            match event {
                AppEvent::MouseMoved { x, y } => self.pointer = Some((*x, *y)),
                AppEvent::MouseLeft => self.pointer = None,
                AppEvent::RegionClicked(name) if name == CLOSE_ACTION => ctx.close(),
                AppEvent::TextChanged { name, text } if name == "child" => {
                    self.text = text.clone();
                }
                AppEvent::Key { vk, pressed: true } | AppEvent::TextKey { vk, .. }
                    if *vk == 0x1B =>
                {
                    ctx.close()
                }
                _ => {}
            }
        }
    }

    fn view(&mut self, ctx: &Context) -> Document {
        let (width, height) = ctx.size();
        let theme = Theme::dark();
        let radius = if ctx.is_maximized() { 0.0 } else { 12.0 };
        let pointer = self.pointer;
        let text = self.text.clone();

        let mut view = View::new(width, height);
        if let Some((x, y)) = pointer {
            view.pointer(x, y);
        }
        view.background_rounded(theme.background, radius);
        view.title_bar("Cloud UI 子窗口", theme.title_bar(), ctx.is_maximized());
        view.column(StackStyle::padded(10.0, 20.0), |ui| {
            ui.label("这是第二个窗口；关掉它不影响主窗口。", theme.label());
            ui.spacer(0.0, 6.0);
            ui.text_edit("child", text.clone(), theme.text_edit());
            ui.label(format!("输入：{text}"), theme.muted());
            ui.spacer(0.0, 6.0);
            ui.label("Esc 关闭子窗口", theme.muted());
        });
        view.build(|text, slot, size| ctx.measure_text(text, slot, size))
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new("warn"))
        .try_init();
    run_native(
        WindowOptions {
            title: "Cloud UI Demo".to_owned(),
            size: (760.0, 1180.0),
            min_size: Some((420.0, 360.0)),
            decorations: Decorations::None,
            top_most: false,
            shadow: true,
            corner_radius: 12.0,
            caption_height: Some(36.0),
            tray: Some(TrayOptions::new("Cloud UI Demo").menu(vec![
                TrayMenuItem::new("show", "显示窗口"),
                TrayMenuItem::new("hide", "隐藏到托盘"),
                TrayMenuItem::new("quit", "退出"),
            ])),
            ..WindowOptions::default()
        },
        Demo::new(),
    )?;
    Ok(())
}
