//! 应用界面文件（JSON）：前端界面与 Rust 逻辑分离。
//!
//! **基本规则**：应用界面设计尽可能写在 JSON 文件里，Rust 只保留状态、事件与交互逻辑；
//! 例外只限库内部控件测试、渲染 / 画布级原型、动态内容暂无法用 JSON 表达的部分，
//! 详见 `docs/design/app-layout.md`。一个页面的布局放在一份 JSON 文件里；
//! 建议对应的 Rust 逻辑文件与布局文件同名（不含后缀），如 `cloud-ui.json` ↔ `cloud-ui.rs`。
//!
//! 产品把窗口内容写在一份 JSON 里（标题、尺寸、页面树、控件），Rust 只保留状态与事件处理：
//! 每帧 `AppLayout::build` 把 JSON 展开成 [`View`]，应用自己的 `Application::view` 不再手写控件。
//!
//! 这是**应用侧布局文件**的一个稳定子集，不是完整的 v2 页面树引擎：当前支持
//! `page` / `stem` / `panel` / `text` / `label` / `text_block` / `text_button` / `button` /
//! `text_edit` / `text_box` / `radio_button` / `check_box` / `switch` / `numeric_slide_rail` /
//! `loading_bar` / `drop_down_button` / `list_box` / `scrollable_page` / `combo_box` /
//! `calendar_box` / `color_box` / `font_box` / `table` / `image` / `active_panel` /
//! `flex_spacer` / `custom` / `spacer`，布局支持 `flex` 的横 / 纵方向、`gap` 与统一 `padding`。
//! 未识别的节点类型 / 不支持的字段值直接报错，不会静默丢掉界面。完整页面树契约见
//! `docs/design/ui-layout.md`。
//!
//! 复合控件（`list_box` / `scrollable_page` / `combo_box` / `calendar_box` / `color_box` /
//! `font_box`）的跨帧状态由
//! [`AppLayout`] 持有；应用在 `Application::update` 里每帧调用 [`AppLayout::update`]，
//! 一次完成同步、事件分发与 [`LayoutEvent`] 收集。低层输入值（文本 / radio / check / switch /
//! slide / 原始 `drop_down_button`）由后端 data 控制。
//!
//! ComboBox / CalendarBox 的辅助窗口（列表 / 日历面板）布局是控件内置的：JSON 只声明按钮、
//! 选项 / 日期与必要尺寸，不描述弹窗布局，应用也不需要再手搭一份弹窗 `View`。
//!
//! 文本字段支持 `{{path.to.value}}` 数据绑定，值来自每帧传入的 `serde_json::Value`；
//! bool / 数字字段（单选、复选、开关、滑轨值、下拉展开态、页面高度等）也支持同样的绑定。
//! 集合字段（`list_box.items` / `combo_box.items` / `table.header` / `table.rows`）既可直接
//! 写静态数组，也可写 `{{path}}` 指向 data 里的数组，构建时每帧重新读取。
//! 所有流式节点支持通用 `visible`（隐藏时整棵子树不建、不占布局）；交互控件的 `enabled`
//! 也支持同样的 bool 绑定。绑定默认严格：缺失、类型错误、未知字段、状态控件重名都会报错；应用可先调用
//! [`AppLayout::validate_data`] 取得完整错误列表。`custom` 节点是画布 / 动态内容的例外：
//! JSON 只留位置，Rust 侧用 [`AppLayout::register_custom`] 注册构建器。

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cloud_ui_core::{Align, Axis, Edges, GridTrack, Justify, NodeId, Rect};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};

use crate::app::{AppEvent, Context, CursorKind, MouseButton, WindowOptions};
use crate::basket::{Basket, BasketError, BasketFileData, BasketFileInfo, BasketIoMode};
use crate::view::{
    ActivePanelStyle, BasketFont, BasketFontStyle, BasketStyle, COLLAPSE_BUTTON, COLLAPSED_HEIGHT,
    COLLAPSED_WIDTH, CalendarBox, CalendarDate, CalendarStyle, ComboBox, ComboBoxStyle,
    DRAG_THRESHOLD, FontSelection, GridStyle, HEADER_HEIGHT, LabelStyle, ListBoxState, ListItem,
    LoadingBarStyle, PrebuiltRow, QuickColorBox, QuickFontBox, RESIZE_BORDER, RESIZE_CORNER, Rgba,
    ScrollablePageState, StackStyle, TableStyle, TextAccessibility, TextBlockStyle, TextEditStyle,
    Theme, TileGridGeometry, TileItem, TileKind, TileSlot, TitleBarButtons, View,
};
use cloud_ui_render::{Color, FontSlot, Pixmap, load_image};
use cloud_ui_text::TextType;

/// 布局文件最大字节数。
const MAX_LAYOUT_BYTES: u64 = 4 * 1024 * 1024;

/// 拖动面板到窗口边缘的吸附距离（点）。
const SNAP_DISTANCE: f32 = 12.0;
/// 拖动至少这么远才允许边缘停靠，避免轻推一下就意外停靠。
const DOCK_MIN_TRAVEL: f32 = 24.0;

/// 面板几何变化（停靠 / 展开 / 收缩）的动画时长。
const PANEL_ANIMATION: Duration = Duration::from_millis(160);
/// 展开完成后内容淡入的时长。
const PANEL_CONTENT_FADE: Duration = Duration::from_millis(140);

/// 子页面来源：磁盘目录（相对布局文件）或内嵌文本表（demo / 测试）。
#[derive(Clone)]
enum LayoutRoot {
    Disk(PathBuf),
    Embedded(Rc<HashMap<String, String>>),
}

/// 应用界面文件。
pub struct AppLayout {
    window: WindowSpec,
    page: ParsedNode,
    state: LayoutState,
    /// `custom` 节点名 → 后端注册的 Rust 构建器（画布 / 动态控件例外）。
    custom: CustomRegistry,
    /// 解析时收集的 `{{path}}` 绑定；`build` 前用它校验 data。
    bindings: Vec<Binding>,
    /// 子页面实例的命名前缀；根布局为空。
    prefix: String,
    /// `active_panel.src` 的解析来源；从字符串解析时为空。
    root: Option<LayoutRoot>,
    /// 嵌套层数；根布局为 0。
    depth: usize,
    /// 最近一次窗口内容区尺寸（点），拖动 / 缩放夹紧用。
    host_size: (f32, f32),
}

/// 绑定类型；严格校验要求 data 里的值类型匹配。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum BindingKind {
    Text,
    Bool,
    Number,
    Color,
    Accessibility,
    LoadingBarStyle,
    ListItems,
    ComboItems,
    TableCells,
    TableRows,
    TableData,
    TileItems,
}

impl BindingKind {
    fn label(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Bool => "bool",
            Self::Number => "number",
            Self::Color => "color",
            Self::Accessibility => "accessibility",
            Self::LoadingBarStyle => "loading_bar style (progress / bounce)",
            Self::ListItems => "list items",
            Self::ComboItems => "string array",
            Self::TableCells => "table cells",
            Self::TableRows => "table rows",
            Self::TableData => "table data",
            Self::TileItems => "tile items",
        }
    }
}

/// 一条 `{{path}}` 绑定。
#[derive(Debug, Clone)]
struct Binding {
    path: String,
    kind: BindingKind,
    location: String,
}

/// 一条绑定校验错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BindingError {
    /// 绑定路径。
    pub path: String,

    /// 期望的 data 类型。
    pub expected: &'static str,

    /// 实际类型 / 缺失。
    pub actual: String,

    /// 出错的节点或字段。
    pub location: String,
}

impl fmt::Display for BindingError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{}：{{{{{}}}}} 期望 {}，实际 {}",
            self.location, self.path, self.expected, self.actual
        )
    }
}

impl std::error::Error for BindingError {}

/// `custom` 节点的 Rust 构建器：前端 JSON 只给位置，后端决定画什么。
pub type CustomBuilder = Box<dyn Fn(&mut View, &Theme, &Value, &str) -> NodeId>;

/// 父子布局共享的 custom 构建器表。
type CustomRegistry = Rc<RefCell<HashMap<String, CustomBuilder>>>;

impl fmt::Debug for AppLayout {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AppLayout")
            .field("window", &self.window)
            .field("page", &self.page)
            .finish_non_exhaustive()
    }
}

/// 布局前端抛给后端的控件事件。
#[derive(Debug, Clone, PartialEq)]
pub enum LayoutEvent {
    /// `list_box` 单选选中行变化。
    ListSelected { name: String, index: usize },

    /// `list_box` 复选集合变化；`selected` 已排序。
    ListSelectionChanged { name: String, selected: Vec<usize> },

    /// `button_slide_rail` 选中项变化。
    ButtonSlideRailSelectedIndexChanged { name: String, selected_index: u16 },

    /// `tile_grid` 中的格子被左键点击。
    TileGridClicked { name: String, index: usize },

    /// `tile_grid` 中的格子被右键点击。
    TileGridSecondaryClicked { name: String, index: usize },

    /// `tile_grid` 的悬停格变化；`None` 表示指针离开全部格子。
    TileGridHovered { name: String, index: Option<usize> },

    /// `combo_box` 选中项变化。
    ComboChanged { name: String, index: usize },

    /// `combo_box` 提交的新文字（选中项或可编辑输入）。
    ComboTextChanged { name: String, text: String },

    /// `calendar_box` 选中日期变化。
    CalendarChanged { name: String, date: CalendarDate },

    /// `color_box` 用户选择了新颜色。
    ColorChanged { name: String, color: Rgba },

    /// `font_box` 用户选择了新字体属性。
    FontChanged {
        name: String,
        selection: FontSelection,
    },

    /// ActivePanel 拖动 / 缩放结束、展开 / 收缩或关闭。
    ActivePanelChanged {
        name: String,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        collapsed: bool,
    },

    /// ActivePanel 因指针按下而改变了叠放顺序（移到最上层）。
    ActivePanelLayerChanged { name: String },

    /// `basket` 收下了拖入的文件；`files` 带唯一标识符、路径与文件名。
    BasketFilesDropped {
        name: String,
        files: Vec<BasketFileInfo>,
    },

    /// `basket` 忽略了某个文件时的警告（例如文件已被其它程序占用）。
    BasketWarning {
        name: String,
        path: PathBuf,
        message: String,
    },

    /// 自绘文本编辑框的正文变化。
    TextChanged { name: String, text: String },

    /// 自绘文本编辑框获得 / 失去焦点。
    TextFocusChanged { name: String, focused: bool },

    /// 自绘文本编辑框的输入法组合串变化。
    TextPreedit { name: String, text: String },

    /// 键盘 Space / Enter 激活了某个控件；应用按控件类型翻转数据。
    ControlActivated { name: String },

    /// 键盘方向键请求步进（数值滑轨等）。
    ControlStep { name: String, delta: i64 },

    /// 按钮被鼠标点击或键盘激活。
    ButtonClicked { name: String },

    /// 复选框切换（鼠标或键盘）。
    CheckBoxChanged { name: String, value: bool },

    /// 开关切换（鼠标或键盘）。
    SwitchChanged { name: String, value: bool },

    /// 单选按钮被选中（鼠标或键盘）。
    RadioButtonChanged {
        name: String,
        group: String,
        index: u64,
        value: bool,
    },

    /// 数值滑轨的值变化（鼠标拖动或键盘步进）。
    NumericSlideRailChanged { name: String, value: i64 },

    /// 非文本控件获得 / 失去键盘焦点。
    FocusChanged { name: String, focused: bool },
}

/// 可聚焦控件的类型；决定 Space / Enter / 方向键怎么处理。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FocusKind {
    Button,
    TextEdit,
    CheckBox,
    Switch,
    Radio,
    NumericSlideRail,
    ButtonSlideRail,
    DropDownButton,
    ComboBox,
    CalendarBox,
    ListBox,
    ColorBox,
    FontBox,
}

/// 本帧构建出来的一个可聚焦控件。
#[derive(Debug, Clone)]
struct FocusEntry {
    name: String,
    kind: FocusKind,
    group: Option<String>,
}

/// 跨帧保存的控件状态；窗口句柄、滚动偏移、弹出窗都在这里。
#[derive(Debug, Clone)]
struct TextDrag {
    name: String,
    anchor: usize,
    /// 双击后拖动按词扩展。
    by_word: bool,
}

#[derive(Debug, Clone, Default)]
struct ButtonSlideRailState {
    selected: usize,
    list: Vec<String>,
}

/// 一个 `basket` 节点的运行状态：文件集合 + 最近一帧的窗口矩形（拖放命中用）。
struct BasketEntry {
    basket: Basket,
    rect: Rc<Cell<Rect>>,
}

impl BasketEntry {
    fn new(max_capacity: u16, filter: Vec<String>) -> Self {
        Self {
            basket: Basket::new(max_capacity, filter),
            rect: Rc::new(Cell::new(Rect::default())),
        }
    }
}

/// `tile_grid` 的命中几何与当前悬停格；几何由 `View` 每帧构建时写回。
struct TileGridEntry {
    geometry: TileGridGeometry,
    hovered: Option<usize>,
}

impl Default for TileGridEntry {
    fn default() -> Self {
        Self {
            geometry: Rc::new(RefCell::new(Vec::new())),
            hovered: None,
        }
    }
}

#[derive(Default)]
struct LayoutState {
    lists: HashMap<String, ListBoxState>,
    /// 应用通过 `AppLayout::set_list_items` 覆盖的列表行（控件名 → 行）。
    list_overrides: HashMap<String, Vec<ListItemSpec>>,
    /// 最近一帧列表实际解析出来的行，`list_items` 查询用。
    list_cache: HashMap<String, Vec<ListItemSpec>>,
    /// 控件事件表：控件名 → (事件名 → 处理器名)。
    event_handlers: HashMap<String, HashMap<String, String>>,
    pages: HashMap<String, ScrollablePageState>,
    combos: HashMap<String, ComboBox>,
    calendars: HashMap<String, CalendarBox>,
    /// 按钮滑轨的选中项：控件名 → 状态。
    rails: HashMap<String, ButtonSlideRailState>,
    /// `hint_box` 的辅助窗口状态：控件名 → 状态。
    hints: HashMap<String, crate::hint_box::HintBox>,
    /// 最近一帧的 `view::Theme`，`hint_box` 辅助窗口配色用。
    theme: Option<Theme>,
    /// 指针位置（内容点）；`hint_box` 判断悬停用。
    pointer: Option<(f32, f32)>,
    /// 列表行的 `RegionClicked` 名字 → (列表名, 行下标)。
    actions: HashMap<String, (String, usize)>,
    /// 应用通过 `AppLayout::set_image` 注册的运行时图片：名字 → 位图。
    images: HashMap<String, Arc<Pixmap>>,
    /// 按文件路径加载过的图片缓存，避免每帧重复解码。
    image_cache: HashMap<PathBuf, Arc<Pixmap>>,
    /// `color_box` 状态：控件名 → 控件。
    color_boxes: HashMap<String, QuickColorBox>,
    /// `font_box` 状态：控件名 → 控件。
    font_boxes: HashMap<String, QuickFontBox>,
    /// `basket` 状态：控件名 → 文件集合与最近一帧矩形。
    baskets: HashMap<String, BasketEntry>,
    /// `tile_grid` 状态：控件名 → 每格几何与悬停项。
    tile_grids: HashMap<String, TileGridEntry>,
    /// 上一次应用的颜色绑定值，避免每帧覆盖用户选择。
    last_color_specs: HashMap<String, Rgba>,
    /// 上一次应用的字体绑定值，避免每帧覆盖用户选择。
    last_font_specs: HashMap<String, ResolvedFontSpec>,
    /// ActivePanel 子页面实例与几何状态。
    panels: HashMap<String, ActivePanelState>,
    /// ActivePanel 的绘制顺序；后写的在上层。
    panel_order: Vec<String>,
    /// 最近一次按下的面板；键盘移动 / 缩放作用在它上面。
    focused_panel: Option<String>,
    /// 实验性自绘编辑框：控件名 → 编辑状态。
    text_edits: HashMap<String, TextEditState>,
    /// 本帧编辑框的布局顺序，`Tab` / `Shift+Tab` 用。
    text_order: Vec<String>,
    /// 本帧所有可聚焦控件的顺序，`Tab` / `Shift+Tab` 用。
    focus_order: Vec<FocusEntry>,
    /// 本帧按钮名字；用于把鼠标 `RegionClicked` 翻译成 [`LayoutEvent::ButtonClicked`]。
    buttons: HashSet<String>,
    /// 本帧控件的当前值；键盘激活时据此生成结构化事件。
    control_values: HashMap<String, ControlValue>,
    /// 非文本控件的当前键盘焦点。
    focused_control: Option<String>,
    /// 实验性自绘编辑框的当前焦点。
    focused_text: Option<String>,
    /// 自绘编辑框的拖选状态。
    text_drag: Option<TextDrag>,
    /// 上一次点击编辑框，用于双击选词。
    last_text_click: Option<(String, Instant, (f32, f32))>,
    /// 连续点击次数（三击全选）。
    text_click_count: u8,
    /// 光标闪烁起点。
    caret_epoch: Option<Instant>,
    events: Vec<LayoutEvent>,
}

#[derive(Debug, Clone, Copy)]
struct ResizeEdges {
    left: bool,
    right: bool,
    top: bool,
    bottom: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PanelPressMode {
    Header,
    Collapse,
    Capsule,
}

struct PanelPress {
    start: (f32, f32),
    mode: PanelPressMode,
}

struct PanelDrag {
    start: (f32, f32),
    origin: (f32, f32),
    moved: bool,
}

struct PanelResize {
    start: (f32, f32),
    origin: Rect,
    edges: ResizeEdges,
}

/// 多行编辑框里 Tab 键的行为（`tab_key_function`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum TabKeyFunction {
    /// 切换焦点到下一个控件（缺省）。
    #[default]
    Focus,
    /// 在光标插入点插入制表符。
    Insert,
    /// 光标所在段落向右缩进；`Shift+Tab` 向左缩进。
    Indent,
}

/// 本帧记录的控件值；键盘激活时据此生成结构化 `LayoutEvent`。
#[derive(Debug, Clone)]
enum ControlValue {
    CheckBox(bool),
    Switch(bool),
    Radio {
        group: String,
        index: u64,
        value: bool,
    },
    NumericSlideRail {
        value: i64,
        minimum: i64,
        maximum: i64,
    },
}

struct TextEditState {
    editor: std::rc::Rc<std::cell::RefCell<cloud_ui_text::Editor>>,
    geometry: std::rc::Rc<crate::view::text_edit::TextGeometry>,
    style: TextEditStyle,
    multiline: bool,
    /// 多行编辑框的 Tab 键行为；单行编辑框固定为 `Focus`。
    tab_key_function: TabKeyFunction,
    last_external: String,
    text_type: TextType,
    /// 数值 / 密码 / 整数范围 / 只读：关闭输入法。
    ime_off: bool,
    /// 失去焦点时保留选中文本（来自 `TextEditStyle`）。
    keep_selection_on_blur: bool,
    /// IMM32 组合串在正文里的字节范围（组合串当正文插入，避免压住后面的字）。
    preedit: Option<std::ops::Range<usize>>,
    /// 上 / 下移动时保留的列位置；鼠标点击或横向移动后清空。
    vertical_goal: Cell<Option<f32>>,
}
impl LayoutState {
    fn push_focus(&mut self, name: &str, kind: FocusKind, group: Option<String>) {
        if self.focus_order.iter().any(|entry| entry.name == name) {
            return;
        }
        self.focus_order.push(FocusEntry {
            name: name.to_owned(),
            kind,
            group,
        });
    }

    fn record_control_value(&mut self, node: &Node, data: &Value) {
        match node {
            Node::Button { name, .. } => {
                self.buttons.insert(name.clone());
            }
            // 自定义节点自己画的可点区域（如 SVG 图标按钮）也按按钮事件报上来。
            Node::Custom { name } => {
                self.buttons.insert(name.clone());
            }
            Node::CheckBox { name, value, .. } | Node::CheckBoxWithLabel { name, value, .. } => {
                self.control_values
                    .insert(name.clone(), ControlValue::CheckBox(value.resolve(data)));
            }
            Node::Switch { name, value, .. } | Node::SwitchWithLabel { name, value, .. } => {
                self.control_values
                    .insert(name.clone(), ControlValue::Switch(value.resolve(data)));
            }
            Node::RadioButton {
                name,
                group,
                index,
                value,
                ..
            }
            | Node::RadioButtonWithLabel {
                name,
                group,
                index,
                value,
                ..
            } => {
                self.control_values.insert(
                    name.clone(),
                    ControlValue::Radio {
                        group: group.clone(),
                        index: *index,
                        value: value.resolve(data),
                    },
                );
            }
            Node::NumericSlideRail {
                name,
                minimum,
                maximum,
                value,
                ..
            } => {
                let value = value.resolve(data).unwrap_or(*minimum as f32).round() as i64;
                let maximum = maximum.resolve(data).unwrap_or(100.0).round() as i64;
                self.control_values.insert(
                    name.clone(),
                    ControlValue::NumericSlideRail {
                        value,
                        minimum: *minimum,
                        maximum,
                    },
                );
            }
            _ => {}
        }
    }

    fn record_focus(&mut self, node: &Node, data: &Value) {
        match node {
            Node::Button { name, enabled, .. } if enabled.resolve(data) => {
                self.push_focus(name, FocusKind::Button, None);
            }
            Node::TextEdit {
                name,
                accessibility,
                ..
            }
            | Node::TextBox {
                name,
                accessibility,
                ..
            } => {
                if !accessibility.resolve(data).is_disabled() {
                    self.push_focus(name, FocusKind::TextEdit, None);
                }
            }
            Node::RadioButton {
                name,
                group,
                enabled,
                ..
            } if enabled.resolve(data) => {
                self.push_focus(name, FocusKind::Radio, Some(group.clone()));
            }
            Node::CheckBox { name, enabled, .. } if enabled.resolve(data) => {
                self.push_focus(name, FocusKind::CheckBox, None);
            }
            Node::Switch { name, enabled, .. } if enabled.resolve(data) => {
                self.push_focus(name, FocusKind::Switch, None);
            }
            Node::CheckBoxWithLabel { name, enabled, .. } if enabled.resolve(data) => {
                self.push_focus(name, FocusKind::CheckBox, None);
            }
            Node::RadioButtonWithLabel {
                name,
                group,
                enabled,
                ..
            } if enabled.resolve(data) => {
                self.push_focus(name, FocusKind::Radio, Some(group.clone()));
            }
            Node::SwitchWithLabel { name, enabled, .. } if enabled.resolve(data) => {
                self.push_focus(name, FocusKind::Switch, None);
            }
            Node::NumericSlideRail { name, enabled, .. } if enabled.resolve(data) => {
                self.push_focus(name, FocusKind::NumericSlideRail, None);
            }
            Node::ButtonSlideRail { name, enabled, .. } if enabled.resolve(data) => {
                self.push_focus(name, FocusKind::ButtonSlideRail, None);
            }
            Node::DropDownButton { name, enabled, .. } if enabled.resolve(data) => {
                self.push_focus(name, FocusKind::DropDownButton, None);
            }
            Node::ComboBox { name, enabled, .. } if enabled.resolve(data) => {
                self.push_focus(name, FocusKind::ComboBox, None);
            }
            Node::CalendarBox { name, enabled, .. } if enabled.resolve(data) => {
                self.push_focus(name, FocusKind::CalendarBox, None);
            }
            Node::ListBox { name, .. } => {
                self.push_focus(name, FocusKind::ListBox, None);
            }
            Node::ColorBox { name, .. } => {
                self.push_focus(name, FocusKind::ColorBox, None);
            }
            Node::FontBox { name, .. } => {
                self.push_focus(name, FocusKind::FontBox, None);
            }
            _ => {}
        }
    }

    /// 按路径取图片；第一次从磁盘 / HEIF 解码并缓存。
    fn image_by_path(&mut self, path: &str) -> Option<Arc<Pixmap>> {
        let path = Path::new(path);
        let key = path.to_path_buf();
        if let Some(image) = self.image_cache.get(&key) {
            return Some(Arc::clone(image));
        }
        match load_image(path) {
            Ok(pixmap) => {
                let image = Arc::new(pixmap);
                self.image_cache.insert(key, Arc::clone(&image));
                Some(image)
            }
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "图片节点加载失败");
                None
            }
        }
    }

    /// 取（或建）自绘编辑状态，并把 data 里的文本同步进编辑器。
    fn text_editor(
        &mut self,
        name: &str,
        text: &str,
        style: &TextEditStyle,
        multiline: bool,
        tab_key_function: TabKeyFunction,
    ) -> (
        std::rc::Rc<std::cell::RefCell<cloud_ui_text::Editor>>,
        std::rc::Rc<crate::view::text_edit::TextGeometry>,
    ) {
        if !self.text_order.iter().any(|item| item == name) {
            self.text_order.push(name.to_owned());
        }
        let focused = self.focused_text.as_deref() == Some(name);
        let ime_off = style.accessibility.is_read_only()
            || style.text_type.needs_ime_off(style.integer_range.is_some());
        let entry = self.text_edits.entry(name.to_owned()).or_insert_with(|| {
            let editor = cloud_ui_text::Editor::new(text)
                .text_type(style.text_type)
                .integer_range(style.integer_range)
                .max_length(style.max_length)
                .read_only(style.accessibility.is_read_only());
            TextEditState {
                editor: std::rc::Rc::new(std::cell::RefCell::new(editor)),
                geometry: std::rc::Rc::new(crate::view::text_edit::TextGeometry::default()),
                style: style.clone(),
                multiline,
                tab_key_function,
                last_external: text.to_owned(),
                text_type: style.text_type,
                ime_off,
                keep_selection_on_blur: style.keep_selection_on_blur,
                preedit: None,
                vertical_goal: Cell::new(None),
            }
        });
        entry.style = style.clone();
        entry.multiline = multiline;
        entry.tab_key_function = tab_key_function;
        entry.ime_off = ime_off;
        entry.keep_selection_on_blur = style.keep_selection_on_blur;
        {
            let mut editor = entry.editor.borrow_mut();
            editor.set_read_only(style.accessibility.is_read_only());
            editor.set_integer_range(style.integer_range);
            editor.set_text_type(style.text_type);
            editor.set_max_length(style.max_length);
        }
        if entry.text_type != style.text_type {
            entry.text_type = style.text_type;
            entry.preedit = None;
            let mut fresh = cloud_ui_text::Editor::new(entry.last_external.as_str())
                .text_type(style.text_type)
                .integer_range(style.integer_range)
                .max_length(style.max_length)
                .read_only(style.accessibility.is_read_only());
            fresh.set_text(text);
            entry.editor = std::rc::Rc::new(std::cell::RefCell::new(fresh));
            entry.last_external = text.to_owned();
            if focused {
                entry.geometry.follow_caret.set(true);
            }
        } else if entry.last_external != text && entry.preedit.is_none() {
            entry.editor.borrow_mut().set_text(text);
            entry.last_external = text.to_owned();
            if focused {
                entry.geometry.follow_caret.set(true);
            }
        }
        (
            std::rc::Rc::clone(&entry.editor),
            std::rc::Rc::clone(&entry.geometry),
        )
    }

    /// 登记一个由外部（如可编辑 ComboBox）持有的编辑器；文本由外部同步，这里只接焦点 / 键鼠。
    fn register_text_editor(
        &mut self,
        name: &str,
        editor: std::rc::Rc<std::cell::RefCell<cloud_ui_text::Editor>>,
        geometry: std::rc::Rc<crate::view::text_edit::TextGeometry>,
        style: &TextEditStyle,
    ) {
        if !self.text_order.iter().any(|item| item == name) {
            self.text_order.push(name.to_owned());
        }
        let entry = self
            .text_edits
            .entry(name.to_owned())
            .or_insert_with(|| TextEditState {
                editor: std::rc::Rc::clone(&editor),
                geometry: std::rc::Rc::clone(&geometry),
                style: style.clone(),
                multiline: false,
                tab_key_function: TabKeyFunction::Focus,
                last_external: String::new(),
                text_type: style.text_type,
                ime_off: style.accessibility.is_read_only()
                    || style.text_type.needs_ime_off(style.integer_range.is_some()),
                keep_selection_on_blur: false,
                preedit: None,
                vertical_goal: Cell::new(None),
            });
        entry.editor = editor;
        entry.geometry = geometry;
        entry.style = style.clone();
        entry.multiline = false;
        entry.tab_key_function = TabKeyFunction::Focus;
        entry.keep_selection_on_blur = false;
        entry.text_type = style.text_type;
        entry.ime_off = style.accessibility.is_read_only()
            || style.text_type.needs_ime_off(style.integer_range.is_some());
        {
            let mut editor = entry.editor.borrow_mut();
            editor.set_read_only(style.accessibility.is_read_only());
            editor.set_integer_range(style.integer_range);
            editor.set_text_type(style.text_type);
            editor.set_max_length(style.max_length);
        }
    }

    /// 光标闪烁：焦点后每 500ms 切换一次。
    fn caret_visible(&self, name: &str) -> bool {
        self.focused_text.as_deref() == Some(name)
            && self
                .caret_epoch
                .is_some_and(|epoch| (epoch.elapsed().as_millis() / 500) % 2 == 0)
    }
}

/// 视觉过渡：逻辑 rect 立即变成目标，绘制时按时间插值。
struct PanelAnimation {
    from: Rect,
    to: Rect,
    started: Instant,
    duration: Duration,
    /// 收缩动画期间仍按展开状态画，结束后再切胶囊。
    keep_expanded_visual: bool,
    /// 动画结束后是否让内容淡入（只用于从胶囊展开）。
    fade_content: bool,
}

struct ActivePanelState {
    /// 标题模板（可能含 `{{...}}`）；为空表示用 fallback。
    title_template: String,
    /// `title` 为空时用子页面 `window.title`，再退回面板名。
    fallback_title: String,
    rect: Rect,
    expanded_size: (f32, f32),
    collapsed: bool,
    visible: bool,
    min_width: f32,
    min_height: f32,
    max_width: Option<f32>,
    max_height: Option<f32>,
    layout: Box<AppLayout>,
    scroll: ScrollablePageState,
    /// 展开动画期间先只画面板框，动画结束后再构建子页面内容。
    content_ready: bool,
    /// 内容淡入的起始时间；展开动画结束后才设置。
    fade_started: Option<Instant>,
    /// 收缩动画开始时保存的滚动偏移；动画结束后恢复，避免小视口把偏移夹成 0。
    scroll_restore: Option<f32>,
    press: Option<PanelPress>,
    drag: Option<PanelDrag>,
    resize: Option<PanelResize>,
    animation: Option<PanelAnimation>,
}

/// 面板几何约束：最小 / 最大尺寸与当前窗口内容区。
#[derive(Debug, Clone, Copy)]
struct PanelLimits {
    min_width: f32,
    min_height: f32,
    max_width: Option<f32>,
    max_height: Option<f32>,
    host: (f32, f32),
}

impl PanelLimits {
    fn of(panel: &ActivePanelState, host: (f32, f32)) -> Self {
        Self {
            min_width: panel.min_width,
            min_height: panel.min_height,
            max_width: panel.max_width,
            max_height: panel.max_height,
            host,
        }
    }
}

impl ActivePanelState {
    /// 这一帧绘制用的矩形；动画期间是插值结果。
    fn visual_rect(&self, now: Instant) -> Rect {
        let Some(animation) = &self.animation else {
            return self.rect;
        };
        let elapsed = now.duration_since(animation.started).as_secs_f32();
        let total = animation.duration.as_secs_f32().max(0.0001);
        if elapsed >= total {
            return self.rect;
        }
        let t = 1.0 - (1.0 - (elapsed / total)).powi(3);
        lerp_rect(animation.from, animation.to, t)
    }

    /// 这一帧绘制用的收缩状态；收缩动画期间继续画展开面板。
    fn visual_collapsed(&self, now: Instant) -> bool {
        if let Some(animation) = &self.animation
            && animation.keep_expanded_visual
            && now.duration_since(animation.started) < animation.duration
        {
            return false;
        }
        self.collapsed
    }

    /// 内容区整体不透明度；展开动画结束后从 0 淡入到 1。
    fn content_opacity(&self, now: Instant) -> f32 {
        let Some(started) = self.fade_started else {
            return 1.0;
        };
        let elapsed = now.duration_since(started).as_secs_f32();
        let total = PANEL_CONTENT_FADE.as_secs_f32().max(0.0001);
        if elapsed >= total {
            return 1.0;
        }
        let t = (elapsed / total).clamp(0.0, 1.0);
        1.0 - (1.0 - t).powi(2)
    }
}

fn lerp_rect(from: Rect, to: Rect, t: f32) -> Rect {
    let lerp = |a: f32, b: f32| a + (b - a) * t;
    Rect::new(
        lerp(from.x, to.x),
        lerp(from.y, to.y),
        lerp(from.width, to.width),
        lerp(from.height, to.height),
    )
}

/// 逻辑 `rect` 已更新为目标，从 `from` 平滑过渡到它。
fn start_panel_animation(
    panel: &mut ActivePanelState,
    from: Rect,
    keep_expanded_visual: bool,
    fade_content: bool,
) {
    if panel.rect == from && !keep_expanded_visual {
        panel.animation = None;
        return;
    }
    panel.animation = Some(PanelAnimation {
        from,
        to: panel.rect,
        started: Instant::now(),
        duration: PANEL_ANIMATION,
        keep_expanded_visual,
        fade_content,
    });
}

/// 文件里的窗口属性。
#[derive(Debug, Clone)]
struct WindowSpec {
    title: String,
    size: (f32, f32),
    title_bar: bool,
    caption_height: Option<f32>,
    corner_radius: f32,
    /// 整窗背景色；`None` = 使用主题 `background`。
    background: Option<Color>,
    show_close: bool,
    show_maximize: bool,
    show_minimize: bool,
    allow_resize: bool,
    /// 最小客户区宽 / 高；`None` = 用创建时的 `size`。
    minimum_width: Option<f32>,
    minimum_height: Option<f32>,
    /// 是否启用窗口高度动画；缺省 false。
    use_window_animation: bool,
    /// 高度动画时长（毫秒）；缺省 220。
    window_animation_time: u32,
    /// 标题栏按钮悬停色；`None` = 使用主题值。
    close_hover_back_color: Option<Color>,
    close_hover_fore_color: Option<Color>,
    minimize_hover_back_color: Option<Color>,
    minimize_hover_fore_color: Option<Color>,
    maximize_hover_back_color: Option<Color>,
    maximize_hover_fore_color: Option<Color>,
}

/// JSON 里的尺寸值：固定点 / 百分比 / 自动 / `{{path}}` 数据绑定。
#[derive(Debug, Clone, PartialEq)]
enum Dimension {
    Fixed(f32),
    Percent(f32),
    Auto,
    Binding(String),
}

/// 解析后的尺寸值。
#[derive(Debug, Clone, Copy, PartialEq)]
enum ResolvedDimension {
    Points(f32),
    Percent(f32),
    Auto,
}

impl Dimension {
    fn resolve(&self, data: &Value) -> Option<ResolvedDimension> {
        match self {
            Self::Fixed(value) => Some(ResolvedDimension::Points(*value)),
            Self::Percent(ratio) => Some(ResolvedDimension::Percent(*ratio)),
            Self::Auto => Some(ResolvedDimension::Auto),
            Self::Binding(path) => lookup_value(data, path)
                .and_then(Value::as_f64)
                .map(|value| ResolvedDimension::Points(value as f32))
                .or_else(|| {
                    tracing::warn!(path, "布局尺寸绑定缺失或不是数字");
                    None
                }),
        }
    }
}

/// 所有流式节点共用的尺寸 / flex 属性。
#[derive(Debug, Clone, Default)]
struct LayoutAttrs {
    width: Option<Dimension>,
    height: Option<Dimension>,
    min_width: Option<f32>,
    max_width: Option<f32>,
    min_height: Option<f32>,
    max_height: Option<f32>,
    grow: Option<f32>,
    shrink: Option<f32>,
    align_self: Option<Align>,
    grid_column: Option<usize>,
    grid_row: Option<usize>,
    column_span: Option<usize>,
    row_span: Option<usize>,
}

impl LayoutAttrs {
    fn apply(&self, view: &mut View, id: NodeId, data: &Value, default_min_width: Option<f32>) {
        if let Some(width) = &self.width {
            match width.resolve(data) {
                Some(ResolvedDimension::Points(points)) => {
                    view.set_width(id, points);
                }
                Some(ResolvedDimension::Percent(ratio)) => {
                    view.set_width_percent(id, ratio);
                }
                Some(ResolvedDimension::Auto) => {
                    view.set_width_auto(id);
                }
                None => {}
            }
        }
        if let Some(height) = &self.height {
            match height.resolve(data) {
                Some(ResolvedDimension::Points(points)) => {
                    view.set_height(id, points);
                }
                Some(ResolvedDimension::Percent(ratio)) => {
                    view.set_height_percent(id, ratio);
                }
                Some(ResolvedDimension::Auto) => {
                    view.set_height_auto(id);
                }
                None => {}
            }
        }
        if let Some(min_width) = self.min_width.or(default_min_width) {
            view.set_min_width(id, min_width);
        }
        if let Some(max_width) = self.max_width {
            view.set_max_width(id, max_width);
        }
        if let Some(min_height) = self.min_height {
            view.set_min_height(id, min_height);
        }
        if let Some(max_height) = self.max_height {
            view.set_max_height(id, max_height);
        }
        if let Some(grow) = self.grow {
            view.set_grow(id, grow);
        }
        if let Some(shrink) = self.shrink {
            view.set_shrink(id, shrink);
        }
        if let Some(align) = self.align_self {
            view.set_align_self(id, align);
        }
        if let Some(column) = self.grid_column {
            view.set_grid_column(id, column);
        }
        if let Some(row) = self.grid_row {
            view.set_grid_row(id, row);
        }
        if let Some(span) = self.column_span {
            view.set_column_span(id, span);
        }
        if let Some(span) = self.row_span {
            view.set_row_span(id, span);
        }
    }
}

/// 解析后的节点：布局属性 + 显隐 + 控件 / 容器内容。
#[derive(Debug, Clone)]
struct ParsedNode {
    attrs: LayoutAttrs,
    /// 通用显隐；`false` 时整棵子树不参与布局。
    visible: BoolSpec,
    /// 控件的事件名 → 脚本处理器名（`events` 表）。
    events: Vec<(String, String)>,
    /// JSON 里的节点类型，用于错误与绑定位置提示。
    kind: String,
    node: Node,
}

/// 容器布局类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StackKind {
    Flex,
    Responsive,
    Grid,
}

/// `page` / `stem` 的布局参数；断点在构建时按窗口宽度覆盖。
#[derive(Debug, Clone)]
struct StackLayout {
    kind: StackKind,
    direction: Direction,
    wrap: bool,
    justify: Justify,
    align: Align,
    gap: f32,
    padding: Edges,
    columns: Vec<GridTrack>,
    rows: Vec<GridTrack>,
    row_gap: Option<f32>,
    column_gap: Option<f32>,
    min_item_width: Option<f32>,
    /// 已按 `max_width` 从大到小排序。
    breakpoints: Vec<Breakpoint>,
}

/// 一个响应式断点；只覆盖布局参数，不改页面树。
#[derive(Debug, Clone, Default)]
struct Breakpoint {
    max_width: f32,
    direction: Option<Direction>,
    wrap: Option<bool>,
    justify: Option<Justify>,
    align: Option<Align>,
    gap: Option<f32>,
    padding: Option<f32>,
    columns: Option<Vec<GridTrack>>,
    rows: Option<Vec<GridTrack>>,
    row_gap: Option<f32>,
    column_gap: Option<f32>,
    min_item_width: Option<f32>,
}

impl StackLayout {
    /// 按窗口内容宽度应用断点；宽断点先应用，窄断点后覆盖。
    fn resolved(&self, host_width: f32) -> Self {
        let mut layout = self.clone();
        for breakpoint in &self.breakpoints {
            if host_width > breakpoint.max_width {
                continue;
            }
            if let Some(value) = breakpoint.direction {
                layout.direction = value;
            }
            if let Some(value) = breakpoint.wrap {
                layout.wrap = value;
            }
            if let Some(value) = breakpoint.justify {
                layout.justify = value;
            }
            if let Some(value) = breakpoint.align {
                layout.align = value;
            }
            if let Some(value) = breakpoint.gap {
                layout.gap = value;
            }
            if let Some(value) = breakpoint.padding {
                layout.padding = Edges::all(value);
            }
            if let Some(value) = &breakpoint.columns {
                layout.columns = value.clone();
            }
            if let Some(value) = &breakpoint.rows {
                layout.rows = value.clone();
            }
            if let Some(value) = breakpoint.row_gap {
                layout.row_gap = Some(value);
            }
            if let Some(value) = breakpoint.column_gap {
                layout.column_gap = Some(value);
            }
            if let Some(value) = breakpoint.min_item_width {
                layout.min_item_width = Some(value);
            }
        }
        layout.breakpoints.clear();
        layout
    }
}

/// 复合控件里的静态文字标签：文本 + 和 `label` / `text` 相同的样式字段。
#[derive(Debug, Clone)]
struct LabelSpec {
    text: String,
    style: TextStyleSpec,
}

/// 布局节点。
#[derive(Debug, Clone)]
enum Node {
    Stack {
        layout: StackLayout,
        children: Vec<ParsedNode>,
    },
    Panel {
        padding: Option<f32>,
        background: Option<ColorToken>,
        radius: Option<f32>,
        border_width: Option<f32>,
        border_color: Option<ColorToken>,
        children: Vec<ParsedNode>,
    },
    Text {
        text: String,
        style: TextStyleSpec,
    },
    TextBlock {
        text: String,
        style: TextStyleSpec,
        auto_wrap: bool,
        max_lines: usize,
        ellipsis: bool,
    },
    /// 静态图片：本地文件路径 / `{{path}}`，或运行时注册的图片名。
    Image {
        src: Option<String>,
        name: Option<String>,
    },
    Button {
        name: String,
        text: String,
        enabled: BoolSpec,
        font_size: Option<f32>,
        background: Option<ColorToken>,
        hover_background: Option<ColorToken>,
        text_color: Option<ColorToken>,
        hover_text_color: Option<ColorToken>,
        selected: BoolSpec,
        selected_background: Option<ColorToken>,
        selected_text_color: Option<ColorToken>,
    },
    TextEdit {
        name: String,
        text: String,
        text_type: TextType,
        accessibility: AccessibilitySpec,
        integer_range: Option<(u32, u32)>,
        placeholder: String,
        family: Option<String>,
        ligature: bool,
        max_length: Option<usize>,
        keep_selection_on_blur: bool,
        background: Option<ColorToken>,
        selection_background: Option<Color>,
        selection_color: Option<Color>,
        opacity: u8,
        line_spacing: u16,
    },
    TextBox {
        name: String,
        text: String,
        auto_wrap: Option<BoolSpec>,
        accessibility: AccessibilitySpec,
        placeholder: String,
        family: Option<String>,
        ligature: bool,
        max_length: Option<usize>,
        keep_selection_on_blur: bool,
        selection_background: Option<Color>,
        selection_color: Option<Color>,
        opacity: u8,
        line_spacing: u16,
        tab_key_function: TabKeyFunction,
    },
    RadioButton {
        name: String,
        group: String,
        index: u64,
        value: BoolSpec,
        enabled: BoolSpec,
    },
    CheckBox {
        name: String,
        value: BoolSpec,
        enabled: BoolSpec,
    },
    Switch {
        name: String,
        value: BoolSpec,
        enabled: BoolSpec,
    },
    CheckBoxWithLabel {
        name: String,
        value: BoolSpec,
        enabled: BoolSpec,
        label: LabelSpec,
        gap: f32,
    },
    RadioButtonWithLabel {
        name: String,
        group: String,
        index: u64,
        value: BoolSpec,
        enabled: BoolSpec,
        label: LabelSpec,
        gap: f32,
    },
    SwitchWithLabel {
        name: String,
        value: BoolSpec,
        enabled: BoolSpec,
        label: LabelSpec,
        gap: f32,
    },
    NumericSlideRail {
        name: String,
        width: f32,
        minimum: i64,
        /// 最大值；可以绑数据（页数这类运行时会变的范围）。
        maximum: NumberSpec,
        value: NumberSpec,
        enabled: BoolSpec,
    },
    /// 静态加载条：没有 name、焦点和事件，外观与进度由 data 绑定控制。
    LoadingBar {
        style: LoadingBarStyleSpec,
        value: NumberSpec,
    },
    ButtonSlideRail {
        name: String,
        list: Vec<String>,
        selected: usize,
        border_color: Option<Color>,
        back_color: Option<Color>,
        slider_color: Option<Color>,
        selected_item_color: Option<Color>,
        normal_item_color: Option<Color>,
        text_size: Option<NumberSpec>,
        padding: Option<f32>,
        gap: Option<f32>,
        radius: Option<f32>,
        thumb_inset: Option<f32>,
        enabled: BoolSpec,
    },
    TileGrid {
        name: String,
        items: BindingList<TileItem>,
        grid_width: NumberSpec,
        grid_height: NumberSpec,
        tile_size: NumberSpec,
        padding: Option<NumberSpec>,
        text_size: Option<NumberSpec>,
        hover_background: Option<ColorToken>,
        hover_border: Option<ColorToken>,
        hover_text: Option<ColorToken>,
    },
    DropDownButton {
        name: String,
        text: String,
        width: f32,
        editable: bool,
        enabled: BoolSpec,
        expanded: BoolSpec,
    },
    FlexSpacer,
    Custom {
        name: String,
    },
    ListBox {
        name: String,
        height: f32,
        /// 最多显示多少项；0 = 沿用 `height`，非 0 时高度按 `min(行数, 这个值)` 算。
        max_visible_items: usize,
        items: BindingList<ListItemSpec>,
        /// 初始选中行；单选最多一个，复选可以是多个。
        selected: Vec<usize>,
        /// 是否复选：点击行切换，而不是替换整组选择。
        multiple: bool,
        /// 行模板子页面文件；与普通文本行二选一。
        subpage: Option<String>,
        /// 展开后的行模板根节点。
        row_template: Option<Box<ParsedNode>>,
    },
    ScrollablePage {
        name: String,
        padding: Option<f32>,
        gap: Option<f32>,
        client_gap: Option<f32>,
        scrollbar: Option<bool>,
        /// 绑定的子页面文件；与 `children` 二选一。
        subpage: Option<String>,
        children: Vec<ParsedNode>,
    },
    /// 圆形提示图标 + 悬停提示小窗。
    HintBox {
        name: String,
        hint_text: String,
        /// 提示文本颜色；缺省用主题正文色。
        text_color: Option<Color>,
        /// 提示文本字体（名称 / 字号 / 字型）；缺省用槽位默认字体与 13 点常规。
        text_font: Option<crate::hint_box::HintFont>,
        /// 边框、点和竖线的颜色；缺省 `#FF333333`。
        shape_color: Option<Color>,
    },
    ComboBox {
        name: String,
        items: BindingList<String>,
        selected: Option<usize>,
        placeholder: String,
        width: f32,
        editable: bool,
        enabled: BoolSpec,
        max_list_height: f32,
        /// 最多显示多少项；0 = 沿用 `max_list_height`，非 0 时下拉高度按行数算。
        max_visible_items: usize,
    },
    CalendarBox {
        name: String,
        selected: Option<CalendarDate>,
        width: f32,
        placeholder: String,
        month_mode: bool,
        enabled: BoolSpec,
    },
    ColorBox {
        name: String,
        color: Option<ColorSpec>,
        use_opacity: BoolSpec,
    },
    FontBox {
        name: String,
        family: Option<String>,
        size: Option<NumberSpec>,
        bold: Option<BoolSpec>,
        light: Option<BoolSpec>,
        italic: Option<BoolSpec>,
        underline: Option<BoolSpec>,
        strike: Option<BoolSpec>,
    },
    /// 篮子：接收拖入文件、占用并管理生命周期。
    Basket {
        name: String,
        max_capacity: u16,
        filter: Vec<String>,
        border_color: Option<ColorToken>,
        border_width: Option<f32>,
        border_dash: bool,
        fill_color: Option<ColorToken>,
        text: String,
        text_color: Option<ColorToken>,
        text_font: Option<BasketFont>,
    },
    ActivePanel(ActivePanelSpec),
    Table(TableSpec),
    Spacer,
}

/// ActivePanel 的 JSON 规格；子页面在布局加载时读入，存进 `ActivePanelState`。
#[derive(Debug, Clone)]
struct ActivePanelSpec {
    name: String,
    title: String,
    src: String,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    min_width: f32,
    min_height: f32,
    max_width: Option<f32>,
    max_height: Option<f32>,
    collapsed: bool,
}

/// 运行时新增 ActivePanel 的参数；字段含义与 JSON `active_panel` 一致。
#[derive(Debug, Clone)]
pub struct ActivePanelOptions {
    pub name: String,
    pub title: String,
    pub src: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub min_width: f32,
    pub min_height: f32,
    pub max_width: Option<f32>,
    pub max_height: Option<f32>,
    pub collapsed: bool,
}

impl ActivePanelOptions {
    /// 用名字与子页面 `src` 建一份缺省参数。
    pub fn new(name: impl Into<String>, src: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            title: String::new(),
            src: src.into(),
            x: 24.0,
            y: 24.0,
            width: 360.0,
            height: 260.0,
            min_width: 160.0,
            min_height: 80.0,
            max_width: None,
            max_height: None,
            collapsed: false,
        }
    }

    fn into_spec(self) -> ActivePanelSpec {
        ActivePanelSpec {
            name: self.name,
            title: self.title,
            src: self.src,
            x: self.x,
            y: self.y,
            width: self.width,
            height: self.height,
            min_width: self.min_width,
            min_height: self.min_height,
            max_width: self.max_width,
            max_height: self.max_height,
            collapsed: self.collapsed,
        }
    }
}

/// 单个 ActivePanel 的可持久化状态。
///
/// `x` / `y` 是当前左上角（收缩状态是胶囊位置）；`width` / `height` 始终是展开状态尺寸。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PanelSnapshot {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub collapsed: bool,
    pub visible: bool,
}

/// 一个 `AppLayout` 的面板层级与几何快照，递归包含每个面板的子页面快照。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PanelLayoutSnapshot {
    /// 绘制顺序（后写的在上层），名字是带前缀的完整名字。
    pub order: Vec<String>,
    /// 完整名字 → 面板状态。
    pub panels: HashMap<String, PanelSnapshot>,
    /// 完整名字 → 该面板子页面的快照。
    pub subpages: HashMap<String, PanelLayoutSnapshot>,
}

/// `list_box` 的一行。
#[derive(Debug, Clone)]
struct ListItemSpec {
    title: String,
    detail: Option<String>,
    action: Option<String>,
}

/// 静态数组，或绑定到 data 里的数组路径。
#[derive(Debug, Clone)]
enum BindingList<T> {
    Static(Vec<T>),
    Binding(String),
}

/// 颜色字段：固定 `#RRGGBB` / `#AARRGGBB`，或 `{{path}}` 字符串绑定。
#[derive(Debug, Clone)]
enum ColorSpec {
    Fixed(Rgba),
    Binding(String),
}

impl ColorSpec {
    fn resolve(&self, data: &Value) -> Option<Rgba> {
        match self {
            Self::Fixed(color) => Some(*color),
            Self::Binding(path) => {
                let text = lookup(data, path)?;
                Rgba::from_hex(&text).or_else(|| {
                    tracing::warn!(path, %text, "颜色绑定不是 #RRGGBB / #AARRGGBB");
                    None
                })
            }
        }
    }
}

/// `font_box` 解析后的绑定值；只比较 / 应用数据里真正写了的字段。
#[derive(Debug, Clone, PartialEq, Eq)]
struct ResolvedFontSpec {
    family: Option<String>,
    size: Option<u32>,
    bold: Option<bool>,
    light: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
    strike: Option<bool>,
}

impl ResolvedFontSpec {
    fn apply(&self, selection: &mut FontSelection) {
        if let Some(family) = &self.family {
            selection.family.clone_from(family);
        }
        if let Some(size) = self.size {
            selection.size = size;
        }
        if let Some(value) = self.bold {
            selection.bold = value;
        }
        if let Some(value) = self.light {
            selection.light = value;
        }
        if let Some(value) = self.italic {
            selection.italic = value;
        }
        if let Some(value) = self.underline {
            selection.underline = value;
        }
        if let Some(value) = self.strike {
            selection.strike = value;
        }
    }
}

/// 布尔字段：固定值或 `{{path}}` 数据绑定。
#[derive(Debug, Clone)]
enum BoolSpec {
    Fixed(bool),
    Binding(String),
}

impl BoolSpec {
    fn resolve(&self, data: &Value) -> bool {
        match self {
            Self::Fixed(value) => *value,
            Self::Binding(path) => lookup_value(data, path)
                .and_then(Value::as_bool)
                .unwrap_or_else(|| {
                    tracing::warn!(path, "布局布尔字段缺失或不是 bool，按 false 处理");
                    false
                }),
        }
    }
}

/// 文本编辑框可接触性：固定枚举或 `{{path}}` 字符串绑定。
#[derive(Debug, Clone)]
enum AccessibilitySpec {
    Fixed(TextAccessibility),
    Binding(String),
}

impl AccessibilitySpec {
    fn resolve(&self, data: &Value) -> TextAccessibility {
        match self {
            Self::Fixed(value) => *value,
            Self::Binding(path) => {
                let Some(value) = lookup_value(data, path) else {
                    tracing::warn!(path, "accessibility 绑定缺失，按完全处理");
                    return TextAccessibility::Full;
                };
                let Some(text) = value.as_str() else {
                    tracing::warn!(path, "accessibility 绑定不是字符串，按完全处理");
                    return TextAccessibility::Full;
                };
                TextAccessibility::from_name(text).unwrap_or_else(|| {
                    tracing::warn!(path, %text, "accessibility 只能是 full / read_only / disabled");
                    TextAccessibility::Full
                })
            }
        }
    }
}

/// `loading_bar.style`：固定枚举或 `{{path}}` 字符串绑定。
#[derive(Debug, Clone)]
enum LoadingBarStyleSpec {
    Fixed(LoadingBarStyle),
    Binding(String),
}

impl LoadingBarStyleSpec {
    fn resolve(&self, data: &Value) -> LoadingBarStyle {
        match self {
            Self::Fixed(style) => *style,
            Self::Binding(path) => lookup_value(data, path)
                .and_then(Value::as_str)
                .and_then(LoadingBarStyle::from_name)
                .unwrap_or_else(|| {
                    tracing::warn!(
                        path,
                        "loading_bar.style 只能是 progress / bounce，按 progress 处理"
                    );
                    LoadingBarStyle::Progress
                }),
        }
    }
}

/// 数字字段：固定值或 `{{path}}` 数据绑定。
#[derive(Debug, Clone)]
enum NumberSpec {
    Fixed(f32),
    Binding(String),
}

impl NumberSpec {
    fn resolve(&self, data: &Value) -> Option<f32> {
        match self {
            Self::Fixed(value) => Some(*value),
            Self::Binding(path) => lookup_value(data, path)
                .and_then(Value::as_f64)
                .map(|value| value as f32)
                .or_else(|| {
                    tracing::warn!(path, "布局数字字段缺失或不是数字");
                    None
                }),
        }
    }
}

/// `table` 的静态配置。
#[derive(Debug, Clone)]
struct TableSpec {
    columns: Vec<GridTrack>,
    header: BindingList<TableCellSpec>,
    rows: BindingList<Vec<TableCellSpec>>,
    /// 行模板：`rows` 绑定对象数组时，每行按这份模板建单元格。
    row_template: Option<Vec<TableCellSpec>>,
    /// `row_template` 模式下的行数据；`None` = 普通二维单元格模式。
    row_values: Option<BindingList<Value>>,
    row_gap: Option<f32>,
    padding: Option<f32>,
    cell_padding: Option<f32>,
    header_background: bool,
    separator: bool,
    full_width: bool,
    /// 单元格内容在行高里的纵向对齐（`cell_align`，缺省 start）。
    cell_justify: Justify,
}

/// `table` 的一个单元格。
#[derive(Debug, Clone)]
struct TableCellSpec {
    content: TableCellContent,
    span: usize,
}

/// 单元格内容：纯文字，或一棵嵌套节点树（按钮 / 开关 / 编辑框等）。
#[derive(Debug, Clone)]
enum TableCellContent {
    Text {
        text: String,
        style: Option<TextStyle>,
    },
    Nodes(Vec<ParsedNode>),
}

#[derive(Debug, Clone, Copy)]
enum Direction {
    Row,
    Column,
}

#[derive(Debug, Clone, Copy)]
enum TextStyle {
    Normal,
    Muted,
    Title,
}

/// 主题语义色 token；JSON 文本 `color` 可写这些名字。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ThemeColor {
    Text,
    Muted,
    Accent,
    AccentText,
    Background,
    Surface,
    SurfaceAlt,
    Border,
    Danger,
    Warning,
    Card,
    Divider,
}

impl ThemeColor {
    fn resolve(self, theme: &Theme) -> Color {
        match self {
            Self::Text => theme.text,
            Self::Muted => theme.muted,
            Self::Accent => theme.accent,
            Self::AccentText => theme.accent_text,
            Self::Background => theme.background,
            Self::Surface => theme.surface,
            Self::SurfaceAlt => theme.surface_alt,
            Self::Border => theme.border,
            Self::Danger => theme.danger,
            Self::Warning => theme.warning,
            Self::Card => theme.card,
            Self::Divider => theme.divider,
        }
    }
}

/// JSON 颜色：主题 token 或字面 `#RRGGBB` / `#AARRGGBB`。
#[derive(Debug, Clone)]
enum ColorToken {
    Theme(ThemeColor),
    Literal(Color),
}

impl ColorToken {
    fn resolve(&self, theme: &Theme) -> Color {
        match self {
            Self::Theme(color) => color.resolve(theme),
            Self::Literal(color) => *color,
        }
    }
}

/// 解析颜色字符串：主题 token 或 `#RRGGBB` / `#AARRGGBB`。
fn parse_color_token_text(text: &str) -> Option<ColorToken> {
    if let Some(color) = parse_color(text) {
        return Some(ColorToken::Literal(color));
    }
    let token = match text.trim() {
        "text" => ThemeColor::Text,
        "muted" => ThemeColor::Muted,
        "accent" => ThemeColor::Accent,
        "accent_text" => ThemeColor::AccentText,
        "background" => ThemeColor::Background,
        "surface" => ThemeColor::Surface,
        "surface_alt" => ThemeColor::SurfaceAlt,
        "border" => ThemeColor::Border,
        "danger" => ThemeColor::Danger,
        "warning" => ThemeColor::Warning,
        "card" => ThemeColor::Card,
        "divider" => ThemeColor::Divider,
        _ => return None,
    };
    Some(ColorToken::Theme(token))
}

/// 颜色字段：固定 token / 颜色字符串，或 `{{path}}` 绑定到同样写法的字符串。
#[derive(Debug, Clone)]
enum ColorValueSpec {
    Fixed(ColorToken),
    Binding(String),
}

impl ColorValueSpec {
    fn resolve(&self, theme: &Theme, data: &Value) -> Option<Color> {
        match self {
            Self::Fixed(token) => Some(token.resolve(theme)),
            Self::Binding(path) => {
                let Some(value) = lookup_value(data, path) else {
                    tracing::warn!(path, "布局颜色绑定缺失");
                    return None;
                };
                let Some(text) = value.as_str() else {
                    tracing::warn!(path, "布局颜色绑定不是字符串");
                    return None;
                };
                let Some(token) = parse_color_token_text(text) else {
                    tracing::warn!(path, %text, "布局颜色绑定不是主题色名或颜色字符串");
                    return None;
                };
                Some(token.resolve(theme))
            }
        }
    }
}

/// `text` / `label` / `text_block` 的样式覆盖；`None` 字段沿用基础 `style`。
#[derive(Debug, Clone, Default)]
struct TextStyleSpec {
    style: Option<TextStyle>,
    color: Option<ColorValueSpec>,
    size: Option<NumberSpec>,
    weight: Option<u16>,
    italic: Option<bool>,
    family: Option<String>,
    line_spacing: Option<f32>,
}

impl TextStyleSpec {
    fn label_style(&self, theme: &Theme, data: &Value) -> LabelStyle {
        let base = self
            .style
            .map_or_else(|| theme.label(), |style| label_style(theme, style));
        let size = self
            .size
            .as_ref()
            .and_then(|size| size.resolve(data))
            .filter(|size| *size > 0.0)
            .unwrap_or(base.size);
        let family = self
            .family
            .as_ref()
            .map(|family| resolve(family, data))
            .or(base.family);
        LabelStyle {
            size,
            slot: base.slot,
            color: self
                .color
                .as_ref()
                .and_then(|color| color.resolve(theme, data))
                .unwrap_or(base.color),
            family,
            weight: self.weight.unwrap_or(base.weight),
            italic: self.italic.unwrap_or(base.italic),
        }
    }

    fn text_block_style(
        &self,
        theme: &Theme,
        data: &Value,
        auto_text_wrapping: bool,
        max_lines: usize,
        ellipsis: bool,
    ) -> TextBlockStyle {
        let label = self.label_style(theme, data);
        TextBlockStyle {
            size: label.size,
            slot: label.slot,
            family: label.family,
            weight: label.weight,
            italic: label.italic,
            color: label.color,
            line_spacing: self
                .line_spacing
                .unwrap_or_else(|| TextBlockStyle::default().line_spacing),
            auto_text_wrapping,
            max_lines,
            ellipsis,
        }
    }
}

/// 布局文件错误。
#[derive(Debug)]
pub struct LayoutError {
    message: String,
}

impl LayoutError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for LayoutError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for LayoutError {}

/// 读一份布局文件，限制大小并去掉 BOM。
fn read_layout_text(path: &Path) -> Result<String, LayoutError> {
    let metadata = std::fs::metadata(path)
        .map_err(|error| LayoutError::new(format!("读不了布局文件 {}：{error}", path.display())))?;
    if metadata.len() > MAX_LAYOUT_BYTES {
        return Err(LayoutError::new(format!(
            "布局文件 {} 太大（{} 字节，上限 {MAX_LAYOUT_BYTES}）",
            path.display(),
            metadata.len()
        )));
    }
    let text = std::fs::read_to_string(path)
        .map_err(|error| LayoutError::new(format!("读不了布局文件 {}：{error}", path.display())))?;
    Ok(text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned())
}

/// 解析 JSON 的纯结构部分；不加载 active_panel 子页面。
fn parse_parts(text: &str) -> Result<(WindowSpec, ParsedNode, Vec<Binding>), LayoutError> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let value: Value = serde_json::from_str(text)
        .map_err(|error| LayoutError::new(format!("不是合法 JSON：{error}")))?;
    let root = value
        .as_object()
        .ok_or_else(|| LayoutError::new("根必须是对象"))?;
    allow_fields(root, "根对象", &["version", "window", "page"])?;
    if let Some(version) = root.get("version").and_then(Value::as_u64)
        && version != 2
    {
        return Err(LayoutError::new(format!(
            "只支持 version: 2（应用布局子集），读到 {version}"
        )));
    }
    let window = root
        .get("window")
        .map(parse_window)
        .transpose()?
        .unwrap_or_else(default_window);
    let page = root
        .get("page")
        .ok_or_else(|| LayoutError::new("缺 page 节点"))?;
    if let Some(value) = page.get("scroll") {
        value
            .as_bool()
            .ok_or_else(|| LayoutError::new("page.scroll 必须是 true / false"))?;
    }
    let page = parse_node(page)?;
    let mut bindings = Vec::new();
    collect_bindings(&page, &mut bindings);
    Ok((window, page, bindings))
}

fn node_children(node: &ParsedNode) -> Option<&[ParsedNode]> {
    match &node.node {
        Node::Stack { children, .. }
        | Node::Panel { children, .. }
        | Node::ScrollablePage { children, .. } => Some(children),
        _ => None,
    }
}

fn contains_active_panel(node: &ParsedNode) -> bool {
    if matches!(node.node, Node::ActivePanel(_)) {
        return true;
    }
    node_children(node).is_some_and(|children| children.iter().any(contains_active_panel))
}

fn contains_subpage(node: &ParsedNode) -> bool {
    if matches!(
        &node.node,
        Node::ScrollablePage {
            subpage: Some(_),
            ..
        } | Node::ListBox {
            subpage: Some(_),
            ..
        }
    ) {
        return true;
    }
    if let Node::Table(table) = &node.node {
        let cell_has_subpage = |cell: &TableCellSpec| match &cell.content {
            TableCellContent::Nodes(nodes) => nodes.iter().any(contains_subpage),
            TableCellContent::Text { .. } => false,
        };
        if let BindingList::Static(cells) = &table.header
            && cells.iter().any(cell_has_subpage)
        {
            return true;
        }
        if let BindingList::Static(rows) = &table.rows
            && rows.iter().any(|cells| cells.iter().any(cell_has_subpage))
        {
            return true;
        }
        if let Some(template) = &table.row_template
            && template.iter().any(cell_has_subpage)
        {
            return true;
        }
    }
    node_children(node).is_some_and(|children| children.iter().any(contains_subpage))
}

/// 把 `scrollable_page.subpage` 指向的页面文件展开成容器的唯一子节点。
fn expand_subpages(
    node: &mut ParsedNode,
    root: &LayoutRoot,
    bindings: &mut Vec<Binding>,
    depth: usize,
) -> Result<(), LayoutError> {
    if depth > 8 {
        return Err(LayoutError::new("subpage 嵌套超过 8 层"));
    }
    match &mut node.node {
        Node::ScrollablePage {
            subpage, children, ..
        } if subpage.is_some() => {
            let src = subpage.as_deref().unwrap().to_owned();
            let (text, next_root) = read_child_layout(root, &src)?;
            let (_window, mut page, mut sub_bindings) = parse_parts(&text)?;
            resolve_image_paths(&mut page, &next_root);
            expand_subpages(&mut page, &next_root, &mut sub_bindings, depth + 1)?;
            // 子页面根节点占满容器宽度；高度按内容自动。
            page.attrs.width = Some(Dimension::Percent(1.0));
            *children = vec![page];
            *subpage = None;
            bindings.append(&mut sub_bindings);
        }
        Node::ListBox {
            name,
            subpage,
            row_template,
            ..
        } if subpage.is_some() => {
            let src = subpage.as_deref().unwrap().to_owned();
            let (text, next_root) = read_child_layout(root, &src)?;
            let (_window, mut page, _sub_bindings) = parse_parts(&text)?;
            resolve_image_paths(&mut page, &next_root);
            expand_subpages(&mut page, &next_root, &mut Vec::new(), depth + 1)?;
            validate_static_template(&page, &format!("list_box {name} 行模板 {src}"))?;
            page.attrs.width = Some(Dimension::Percent(1.0));
            *row_template = Some(Box::new(page));
            *subpage = None;
        }
        Node::Stack { children, .. }
        | Node::Panel { children, .. }
        | Node::ScrollablePage { children, .. } => {
            for child in children {
                expand_subpages(child, root, bindings, depth)?;
            }
        }
        Node::Table(table) => {
            if let BindingList::Static(cells) = &mut table.header {
                for cell in cells {
                    expand_table_cell_subpages(cell, root, bindings, depth)?;
                }
            }
            if let BindingList::Static(rows) = &mut table.rows {
                for cells in rows {
                    for cell in cells {
                        expand_table_cell_subpages(cell, root, bindings, depth)?;
                    }
                }
            }
            if let Some(template) = &mut table.row_template {
                for cell in template {
                    expand_table_cell_subpages(cell, root, bindings, depth)?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn expand_table_cell_subpages(
    cell: &mut TableCellSpec,
    root: &LayoutRoot,
    bindings: &mut Vec<Binding>,
    depth: usize,
) -> Result<(), LayoutError> {
    if let TableCellContent::Nodes(nodes) = &mut cell.content {
        for node in nodes {
            expand_subpages(node, root, bindings, depth)?;
        }
    }
    Ok(())
}

fn ensure_active_panel_placement(page: &ParsedNode) -> Result<(), LayoutError> {
    fn check(node: &ParsedNode, direct_child: bool) -> Result<(), LayoutError> {
        if let Node::ActivePanel(spec) = &node.node
            && !direct_child
        {
            return Err(LayoutError::new(format!(
                "active_panel {} 必须直接放在页面根节点下",
                spec.name
            )));
        }
        if let Some(children) = node_children(node) {
            for child in children {
                check(child, false)?;
            }
        }
        Ok(())
    }
    if matches!(page.node, Node::ActivePanel(_)) {
        return Err(LayoutError::new("页面根节点不能是 active_panel"));
    }
    if let Some(children) = node_children(page) {
        for child in children {
            check(child, true)?;
        }
    }
    Ok(())
}

fn root_active_panel_specs(page: &ParsedNode) -> Vec<ActivePanelSpec> {
    node_children(page)
        .unwrap_or_default()
        .iter()
        .filter_map(|child| match &child.node {
            Node::ActivePanel(spec) => Some(spec.clone()),
            _ => None,
        })
        .collect()
}

/// 按来源读出子页面文本，并返回该子页面自己的来源。
fn read_child_layout(root: &LayoutRoot, src: &str) -> Result<(String, LayoutRoot), LayoutError> {
    match root {
        LayoutRoot::Disk(base) => {
            let path = base.join(src);
            let text = read_layout_text(&path)?;
            let next = path
                .parent()
                .map(|parent| LayoutRoot::Disk(parent.to_path_buf()));
            Ok((text, next.unwrap_or_else(|| root.clone())))
        }
        LayoutRoot::Embedded(map) => map.get(src).cloned().map_or_else(
            || Err(LayoutError::new(format!("内嵌布局里找不到子页面 {src}"))),
            |text| {
                if text.len() as u64 > MAX_LAYOUT_BYTES {
                    return Err(LayoutError::new(format!(
                        "子页面 {src} 太大（{} 字节，上限 {MAX_LAYOUT_BYTES}）",
                        text.len()
                    )));
                }
                Ok((text, root.clone()))
            },
        ),
    }
}

/// 把静态 `image.src` 的相对路径按布局文件目录展开；带 `{{...}}` 的运行时路径不动。
fn resolve_image_paths(node: &mut ParsedNode, root: &LayoutRoot) {
    let LayoutRoot::Disk(base) = root else {
        return;
    };
    match &mut node.node {
        Node::Image { src: Some(src), .. } if !src.contains("{{") => {
            let path = Path::new(src.as_str());
            if path.is_relative() {
                *src = base.join(path).to_string_lossy().into_owned();
            }
        }
        Node::Stack { children, .. }
        | Node::Panel { children, .. }
        | Node::ScrollablePage { children, .. } => {
            for child in children {
                resolve_image_paths(child, root);
            }
        }
        Node::ListBox {
            row_template: Some(template),
            ..
        } => resolve_image_paths(template, root),
        Node::Table(table) => {
            if let BindingList::Static(cells) = &mut table.header {
                for cell in cells {
                    resolve_table_cell_image_paths(cell, root);
                }
            }
            if let BindingList::Static(rows) = &mut table.rows {
                for cells in rows {
                    for cell in cells {
                        resolve_table_cell_image_paths(cell, root);
                    }
                }
            }
            if let Some(template) = &mut table.row_template {
                for cell in template {
                    resolve_table_cell_image_paths(cell, root);
                }
            }
        }
        _ => {}
    }
}

fn resolve_table_cell_image_paths(cell: &mut TableCellSpec, root: &LayoutRoot) {
    if let TableCellContent::Nodes(nodes) = &mut cell.content {
        for node in nodes {
            resolve_image_paths(node, root);
        }
    }
}

fn prefix_node(node: &mut ParsedNode, prefix: &str) {
    let name = |value: &mut String| {
        if !value.starts_with(prefix) {
            *value = format!("{prefix}{value}");
        }
    };
    match &mut node.node {
        Node::Button { name: value, .. }
        | Node::TextEdit { name: value, .. }
        | Node::TextBox { name: value, .. }
        | Node::CheckBox { name: value, .. }
        | Node::Switch { name: value, .. }
        | Node::CheckBoxWithLabel { name: value, .. }
        | Node::SwitchWithLabel { name: value, .. }
        | Node::NumericSlideRail { name: value, .. }
        | Node::ButtonSlideRail { name: value, .. }
        | Node::HintBox { name: value, .. }
        | Node::DropDownButton { name: value, .. }
        | Node::Custom { name: value }
        | Node::ListBox { name: value, .. }
        | Node::ScrollablePage { name: value, .. }
        | Node::ComboBox { name: value, .. }
        | Node::CalendarBox { name: value, .. }
        | Node::ColorBox { name: value, .. }
        | Node::FontBox { name: value, .. }
        | Node::Basket { name: value, .. }
        | Node::TileGrid { name: value, .. } => name(value),
        Node::RadioButton {
            name: value, group, ..
        } => {
            name(value);
            if !group.starts_with(prefix) {
                *group = format!("{prefix}{group}");
            }
        }
        Node::RadioButtonWithLabel {
            name: value, group, ..
        } => {
            name(value);
            if !group.starts_with(prefix) {
                *group = format!("{prefix}{group}");
            }
        }
        Node::ActivePanel(spec) => name(&mut spec.name),
        _ => {}
    }
    match &mut node.node {
        Node::ListBox {
            items,
            row_template,
            ..
        } => {
            if let BindingList::Static(items) = items {
                for item in items {
                    if let Some(action) = &mut item.action
                        && !action.starts_with(prefix)
                    {
                        *action = format!("{prefix}{action}");
                    }
                }
            }
            if let Some(template) = row_template {
                prefix_node(template, prefix);
            }
        }
        Node::Stack { children, .. }
        | Node::Panel { children, .. }
        | Node::ScrollablePage { children, .. } => {
            for child in children {
                prefix_node(child, prefix);
            }
        }
        Node::Table(table) => {
            if let BindingList::Static(cells) = &mut table.header {
                for cell in cells {
                    prefix_table_cell(cell, prefix);
                }
            }
            if let BindingList::Static(rows) = &mut table.rows {
                for cells in rows {
                    for cell in cells {
                        prefix_table_cell(cell, prefix);
                    }
                }
            }
            if let Some(template) = &mut table.row_template {
                for cell in template {
                    prefix_table_cell(cell, prefix);
                }
            }
        }
        _ => {}
    }
}

fn prefix_table_cell(cell: &mut TableCellSpec, prefix: &str) {
    if let TableCellContent::Nodes(nodes) = &mut cell.content {
        for node in nodes {
            prefix_node(node, prefix);
        }
    }
}

impl AppLayout {
    /// 读一份 JSON 布局文件。
    pub fn load(path: impl AsRef<Path>) -> Result<Self, LayoutError> {
        let path = path.as_ref();
        let text = read_layout_text(path)?;
        let (window, page, bindings) = parse_parts(&text).map_err(|error| {
            LayoutError::new(format!("布局文件 {}：{}", path.display(), error.message))
        })?;
        let base = path
            .parent()
            .map(|parent| LayoutRoot::Disk(parent.to_path_buf()));
        Self::build_from_parts(
            window,
            page,
            bindings,
            base,
            String::new(),
            Rc::new(RefCell::new(HashMap::new())),
            0,
        )
        .map_err(|error| {
            LayoutError::new(format!("布局文件 {}：{}", path.display(), error.message))
        })
    }

    /// 从 JSON 文本解析，子页面 `src` 由 `sources` 的键值表提供。
    ///
    /// 用于 `include_str!` 的内嵌 demo / 单元测试，不读磁盘。
    pub fn parse_with_sources(text: &str, sources: &[(&str, &str)]) -> Result<Self, LayoutError> {
        let (window, page, bindings) = parse_parts(text)?;
        let map: HashMap<String, String> = sources
            .iter()
            .map(|(name, text)| ((*name).to_owned(), (*text).to_owned()))
            .collect();
        Self::build_from_parts(
            window,
            page,
            bindings,
            Some(LayoutRoot::Embedded(Rc::new(map))),
            String::new(),
            Rc::new(RefCell::new(HashMap::new())),
            0,
        )
    }

    /// 从 JSON 文本解析。
    ///
    /// 含 `active_panel` 的布局必须用 [`AppLayout::load`] 或
    /// [`AppLayout::parse_with_sources`]，因为子页面 `src` 要另行解析。
    pub fn parse(text: &str) -> Result<Self, LayoutError> {
        let (window, page, bindings) = parse_parts(text)?;
        if contains_active_panel(&page) {
            return Err(LayoutError::new(
                "active_panel 需要从文件加载（src 相对布局文件），请使用 AppLayout::load",
            ));
        }
        if contains_subpage(&page) {
            return Err(LayoutError::new(
                "scrollable_page.subpage 需要从文件加载（路径相对布局文件），请使用 AppLayout::load 或 AppLayout::parse_with_sources",
            ));
        }
        validate_unique_names(&page)?;
        let mut state = LayoutState::default();
        collect_state(&page, &mut state);
        Ok(Self {
            window,
            page,
            state,
            custom: Rc::new(RefCell::new(HashMap::new())),
            bindings,
            prefix: String::new(),
            root: None,
            depth: 0,
            host_size: (0.0, 0.0),
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn build_from_parts(
        window: WindowSpec,
        mut page: ParsedNode,
        mut bindings: Vec<Binding>,
        root: Option<LayoutRoot>,
        prefix: String,
        custom: CustomRegistry,
        depth: usize,
    ) -> Result<Self, LayoutError> {
        if depth > 8 {
            return Err(LayoutError::new("active_panel 嵌套超过 8 层"));
        }
        if let Some(root) = &root {
            resolve_image_paths(&mut page, root);
            expand_subpages(&mut page, root, &mut bindings, depth)?;
        } else if contains_subpage(&page) {
            return Err(LayoutError::new(
                "scrollable_page.subpage 需要从文件加载（路径相对布局文件）",
            ));
        }
        if !prefix.is_empty() {
            prefix_node(&mut page, &prefix);
            let label = prefix.trim_end_matches('/');
            for binding in &mut bindings {
                binding.location = format!("子页面 {label} > {}", binding.location);
            }
        }
        ensure_active_panel_placement(&page)?;
        validate_unique_names(&page)?;
        let mut state = LayoutState::default();
        collect_state(&page, &mut state);
        let mut layout = Self {
            window,
            page,
            state,
            custom,
            bindings,
            prefix,
            root,
            depth,
            host_size: (0.0, 0.0),
        };
        layout.load_active_panels()?;
        Ok(layout)
    }

    fn load_active_panels(&mut self) -> Result<(), LayoutError> {
        let specs = root_active_panel_specs(&self.page);
        for spec in specs {
            let key = self.qualified(&spec.name);
            let state = self.panel_state_from_spec(&spec)?;
            self.state.panel_order.push(key.clone());
            self.state.panels.insert(key, state);
        }
        Ok(())
    }

    /// 从 JSON 规格加载子页面并生成面板状态；`active_panel` 加载与动态添加共用。
    fn panel_state_from_spec(
        &self,
        spec: &ActivePanelSpec,
    ) -> Result<ActivePanelState, LayoutError> {
        if spec.min_width > spec.max_width.unwrap_or(f32::INFINITY) {
            return Err(LayoutError::new(format!(
                "active_panel {} 的 min_width 大于 max_width",
                spec.name
            )));
        }
        if spec.min_height > spec.max_height.unwrap_or(f32::INFINITY) {
            return Err(LayoutError::new(format!(
                "active_panel {} 的 min_height 大于 max_height",
                spec.name
            )));
        }
        let root = self.root.clone().ok_or_else(|| {
            LayoutError::new(format!(
                "active_panel {} 没有布局文件基准目录，不能用 AppLayout::parse",
                spec.name
            ))
        })?;
        let (text, sub_root) = read_child_layout(&root, &spec.src).map_err(|error| {
            LayoutError::new(format!(
                "active_panel {} 的子页面：{}",
                spec.name, error.message
            ))
        })?;
        let (sub_window, sub_page, sub_bindings) = parse_parts(&text).map_err(|error| {
            LayoutError::new(format!("子页面 {}：{}", spec.name, error.message))
        })?;
        let sub_prefix = format!("{}/", self.qualified(&spec.name));
        let sub = Self::build_from_parts(
            sub_window,
            sub_page,
            sub_bindings,
            Some(sub_root),
            sub_prefix,
            Rc::clone(&self.custom),
            self.depth + 1,
        )?;
        let fallback_title = if !sub.window.title.trim().is_empty() {
            sub.window.title.clone()
        } else {
            spec.name.clone()
        };
        let width = spec
            .width
            .max(spec.min_width)
            .min(spec.max_width.unwrap_or(f32::INFINITY))
            .max(1.0);
        let height = spec
            .height
            .max(spec.min_height)
            .min(spec.max_height.unwrap_or(f32::INFINITY))
            .max(1.0);
        let rect = if spec.collapsed {
            Rect::new(spec.x, spec.y, COLLAPSED_WIDTH, COLLAPSED_HEIGHT)
        } else {
            Rect::new(spec.x, spec.y, width, height)
        };
        Ok(ActivePanelState {
            title_template: spec.title.clone(),
            fallback_title,
            rect,
            expanded_size: (width, height),
            collapsed: spec.collapsed,
            visible: true,
            min_width: spec.min_width.max(1.0),
            min_height: spec.min_height.max(1.0),
            max_width: spec.max_width,
            max_height: spec.max_height,
            layout: Box::new(sub),
            scroll: ScrollablePageState::default(),
            content_ready: !spec.collapsed,
            fade_started: None,
            scroll_restore: None,
            press: None,
            drag: None,
            resize: None,
            animation: None,
        })
    }

    /// 注册一个 `custom` 节点的 Rust 构建器。
    ///
    /// 这是给画布 / 动态内容留的例外：JSON 只写节点位置与名字，具体绘制由后端提供；
    /// 普通控件仍应使用内置节点类型。
    pub fn register_custom(
        &mut self,
        name: impl Into<String>,
        builder: impl Fn(&mut View, &Theme, &Value, &str) -> NodeId + 'static,
    ) {
        let name = format!("{}{}", self.prefix, name.into());
        self.custom.borrow_mut().insert(name, Box::new(builder));
    }

    /// 注册（或替换）一张运行时图片，供 JSON `image` 节点的 `"name"` 引用。
    ///
    /// 应用在 `view()` 里每帧把最新的 `Arc<Pixmap>` 放进来即可；没有注册时 `image`
    /// 节点按 `"src"` 读文件。名字只在当前 `AppLayout` 内有效。
    pub fn set_image(&mut self, name: impl Into<String>, image: Arc<Pixmap>) {
        self.state.images.insert(name.into(), image);
    }

    /// 删除运行时图片；返回是否删除了已有条目。
    pub fn remove_image(&mut self, name: &str) -> bool {
        self.state.images.remove(name).is_some()
    }

    /// 文件里的窗口属性，转成 [`WindowOptions`]。
    pub fn window(&self) -> WindowOptions {
        let mut options = WindowOptions {
            title: self.window.title.clone(),
            size: self.window.size,
            minimum_width: self.window.minimum_width,
            minimum_height: self.window.minimum_height,
            use_window_animation: self.window.use_window_animation,
            window_animation_time: self.window.window_animation_time,
            caption_height: self.window.caption_height,
            corner_radius: self.window.corner_radius,
            show_close: self.window.show_close,
            show_maximize: self.window.show_maximize,
            show_minimize: self.window.show_minimize,
            allow_resize: self.window.allow_resize,
            ..Default::default()
        };
        if self.window.title_bar && options.caption_height.is_none() {
            options.caption_height = Some(36.0);
        }
        options
    }

    /// 每帧调用一次：同步弹出窗、处理本帧全部事件、返回布局控件事件。
    ///
    /// 普通应用用这个入口即可；`sync` / `handle` / `take_events` 留给需要自己拆分流程的场景。
    #[must_use]
    pub fn update(&mut self, ctx: &Context) -> Vec<LayoutEvent> {
        self.host_size = ctx.size();
        self.sync(ctx);
        self.clamp_all_panels();
        for event in ctx.events() {
            self.handle(ctx, event);
        }
        for color_box in self.state.color_boxes.values_mut() {
            color_box.sync(ctx);
        }
        for font_box in self.state.font_boxes.values_mut() {
            font_box.sync(ctx);
        }
        self.sync_hint_boxes(ctx);
        // 事件里刚启动的动画要立刻安排下一帧，否则要等下一次输入 / 重绘才会动。
        if self.has_panel_animation() {
            ctx.request_redraw();
        }
        {
            ctx.set_ime_caret(self.text_caret_area());
            ctx.set_ime_disabled(self.numeric_text_focus());
            if self.has_text_focus() {
                self.sync_text_store();
                ctx.request_redraw_after(Duration::from_millis(500));
            } else {
                crate::text_tsf::clear_focus();
            }
        }
        self.take_events()
    }

    /// 推进 `hint_box` 的悬停 / 淡入淡出；有动画时持续重绘。
    fn sync_hint_boxes(&mut self, ctx: &Context) {
        let Some(theme) = self.state.theme else {
            return;
        };
        let pointer = self.state.pointer;
        let hovered = pointer.and_then(|point| {
            self.state
                .hints
                .iter()
                .find(|(_, hint)| hint.hovered_at(ctx, point))
                .map(|(name, _)| name.clone())
        });
        if let Some(name) = &hovered {
            for (other, hint) in &mut self.state.hints {
                if other != name {
                    hint.close();
                }
            }
        }
        let mut animating = false;
        for (name, hint) in &mut self.state.hints {
            hint.update(ctx, hovered.as_deref() == Some(name), theme);
            animating |= hint.animating();
        }
        if animating {
            ctx.request_redraw();
        }
        for panel in self.state.panels.values_mut() {
            panel.layout.sync_hint_boxes(ctx);
        }
    }

    /// 递归找当前获得焦点的自绘编辑框光标区域（窗口坐标）。
    fn text_caret_area(&self) -> Option<(f32, f32, f32, f32)> {
        if let Some(name) = &self.state.focused_text
            && let Some(state) = self.state.text_edits.get(name)
        {
            // 数字 / 整数范围 / 只读不接输入法：不上报光标（窗口壳会收回 TSF 焦点）。
            if state.ime_off {
                return None;
            }
            if let Some(caret) = state.geometry.layout.borrow().as_ref().map(|l| l.caret) {
                // `TextGeometry` 存的是窗口坐标（taffy 绝对位置），不能再加面板偏移。
                let content = state.geometry.content.get();
                let scroll = state.geometry.scroll.get();
                let scroll_x = state.geometry.scroll_x.get();
                return Some((
                    content.x + caret.x - scroll_x,
                    content.y + caret.y - scroll,
                    2.0,
                    caret.height,
                ));
            }
        }
        self.state
            .panels
            .values()
            .find_map(|panel| panel.layout.text_caret_area())
    }

    /// 递归判断是否有自绘编辑框持有焦点。
    fn has_text_focus(&self) -> bool {
        self.state.focused_text.is_some()
            || self
                .state
                .panels
                .values()
                .any(|panel| panel.layout.has_text_focus())
    }

    /// 指针是否落在某个自绘编辑框里（含子页面）。
    fn has_text_edit_at(&self, point: (f32, f32)) -> bool {
        if self.state.text_edits.values().any(|state| {
            let geometry = &state.geometry;
            state.style.accessibility != TextAccessibility::Disabled
                && contains(geometry.rect.get(), point.0, point.1)
                && !geometry.on_scrollbar(point)
        }) {
            return true;
        }
        self.state.panels.values().any(|panel| {
            panel.visible
                && !panel.collapsed
                && contains(panel.rect, point.0, point.1)
                && panel.layout.has_text_edit_at(point)
        })
    }

    /// 递归判断当前焦点是否在数字 / 只读编辑框上（窗口壳据此禁用输入法）。
    fn numeric_text_focus(&self) -> bool {
        if let Some(name) = &self.state.focused_text {
            return self
                .state
                .text_edits
                .get(name)
                .is_some_and(|state| state.ime_off);
        }
        self.state
            .panels
            .values()
            .any(|panel| panel.layout.numeric_text_focus())
    }

    /// 把获得焦点的编辑框文本与选区同步给 TSF 文本存储。
    pub(crate) fn sync_text_store(&self) {
        // 对话框里的自绘输入正在用同一个文本存储：主窗口这一帧让位。
        if crate::text_tsf::is_blocked() {
            return;
        }
        if let Some(name) = &self.state.focused_text
            && let Some(state) = self.state.text_edits.get(name)
        {
            let editor = state.editor.borrow();
            let cursor = editor.cursor();
            crate::text_tsf::sync(name, editor.text(), cursor.anchor, cursor.caret);
            drop(editor);
            // 输入法按组合区间起点定位候选窗；这里提供任意位置的光标矩形。
            let geometry = state.geometry.clone();
            crate::text_tsf::set_rect_provider(Some(Box::new(move |byte| {
                let layout = geometry.layout.borrow();
                let layout = layout.as_ref()?;
                let rect = layout.caret_rect_at(byte)?;
                let content = geometry.content.get();
                Some((
                    content.x + rect.x - geometry.scroll_x.get(),
                    content.y + rect.y - geometry.scroll.get(),
                    rect.height,
                ))
            })));
            return;
        }
        for panel in self.state.panels.values() {
            panel.layout.sync_text_store();
        }
    }

    /// 本布局或任意子页面里是否还有面板动画在跑。
    fn has_panel_animation(&self) -> bool {
        self.state.panels.values().any(|panel| {
            panel.animation.is_some()
                || panel.fade_started.is_some()
                || panel.layout.has_panel_animation()
        })
    }

    /// 每帧在 `Application::update` 里、处理事件前调用：推进下拉框 / 日历的弹出窗状态。
    pub fn sync(&mut self, ctx: &Context) {
        for combo in self.state.combos.values_mut() {
            combo.sync(ctx);
        }
        for calendar in self.state.calendars.values_mut() {
            calendar.sync();
        }
        let now = Instant::now();
        let animating = self.finish_panel_animations(now);
        for panel in self.state.panels.values_mut() {
            let host = if panel.collapsed {
                (1.0, 1.0)
            } else {
                (
                    panel.rect.width.max(1.0),
                    (panel.rect.height - HEADER_HEIGHT).max(1.0),
                )
            };
            panel.layout.host_size = host;
            panel.layout.sync(ctx);
            if !panel.collapsed && panel.animation.is_none() {
                panel.layout.clamp_all_panels();
            }
        }
        if animating {
            ctx.request_redraw();
        }
    }

    /// 推进面板动画，返回是否仍有动画在跑。
    fn finish_panel_animations(&mut self, now: Instant) -> bool {
        let mut animating = false;
        for panel in self.state.panels.values_mut() {
            let mut shrink_finished = false;
            if let Some(animation) = &panel.animation {
                if now.duration_since(animation.started) >= animation.duration {
                    shrink_finished = animation.keep_expanded_visual;
                    let fade_content = animation.fade_content;
                    panel.animation = None;
                    panel.content_ready = !panel.collapsed;
                    if fade_content && !panel.collapsed {
                        panel.fade_started = Some(now);
                    }
                } else {
                    animating = true;
                }
            }
            if let Some(started) = panel.fade_started {
                if now.duration_since(started) >= PANEL_CONTENT_FADE {
                    panel.fade_started = None;
                } else {
                    animating = true;
                }
            }
            if shrink_finished
                && panel.collapsed
                && let Some(offset) = panel.scroll_restore.take()
            {
                panel.scroll.offset.set(offset);
            }
        }
        animating
    }

    /// 把这一帧的应用事件转给布局里的复合控件，并收集界面事件。
    ///
    /// 通常由 [`AppLayout::update`] 调用；只有自己拆分同步 / 事件流程时才直接调它。
    pub fn handle(&mut self, ctx: &Context, event: &AppEvent) {
        self.handle_at(ctx, event, (0.0, 0.0), (0.0, 0.0), true);
    }

    /// `offset` 是本布局坐标原点相对父布局的偏移；嵌套面板收到的指针事件要换成局部坐标。
    /// `doc_offset` 是本布局局部坐标原点在根文档里的偏移，用来把 `tile_grid` 几何对齐到指针坐标。
    fn handle_at(
        &mut self,
        ctx: &Context,
        event: &AppEvent,
        offset: (f32, f32),
        doc_offset: (f32, f32),
        set_cursor: bool,
    ) {
        let translated = translate_event(event, -offset.0, -offset.1);
        let event = translated.as_ref().unwrap_or(event);
        if let AppEvent::FilesDropped { x, y, paths } = event {
            self.drop_files_at(*x, *y, paths);
            return;
        }
        match event {
            AppEvent::MouseMoved { x, y } => self.state.pointer = Some((*x, *y)),
            AppEvent::MouseLeft => self.state.pointer = None,
            _ => {}
        }
        if let AppEvent::ButtonSlideRailWheel { name, delta } = event {
            self.wheel_button_slide_rail(name, *delta);
        }
        self.translate_control_event(event);
        self.handle_tile_grid_pointer(event, doc_offset);
        if matches!(event, AppEvent::MouseButton { pressed: true, .. })
            && self.state.focused_text.is_none()
        {
            self.clear_control_focus();
        }
        if let AppEvent::RegionClicked(name) = event
            && let Some(entry) = self
                .state
                .focus_order
                .iter()
                .find(|entry| {
                    (entry.name == *name
                        || (matches!(entry.kind, FocusKind::ListBox | FocusKind::ButtonSlideRail)
                            && name.starts_with(&format!("{}#", entry.name))))
                        && entry.kind != FocusKind::TextEdit
                })
                .cloned()
        {
            self.focus_control(&entry);
        }
        if let AppEvent::Key {
            vk: 0x09,
            pressed: true,
        } = event
            && !ctx.ctrl_down()
        {
            if self.handle_text_tab(ctx.shift_down()) {
                return;
            }
            if self.cycle_focus(ctx.shift_down()) {
                return;
            }
        }
        if self.handle_self_drawn_text(
            ctx.shift_down(),
            ctx.ctrl_down(),
            Some(ctx.hwnd()),
            offset,
            event,
        ) {
            return;
        }
        if self.handle_tile_grid_secondary(event, doc_offset) {
            return;
        }
        if self.handle_control_key(ctx, event) {
            return;
        }
        // 同一时间只保留一个下拉式辅助窗口，避免两个顶层弹出窗互相抢焦点。
        if let AppEvent::DropDownButtonChanged {
            name,
            expanded: true,
        } = event
        {
            for (other, combo) in self.state.combos.iter_mut() {
                if other != name {
                    combo.close();
                }
            }
            for (other, calendar) in self.state.calendars.iter_mut() {
                if other != name {
                    calendar.close();
                }
            }
        }

        self.handle_active_panels(ctx, event, set_cursor);
        for panel in self.state.panels.values_mut() {
            let child_offset = (
                panel.rect.x,
                panel.rect.y + HEADER_HEIGHT - panel.scroll.offset.get(),
            );
            panel.layout.handle_at(
                ctx,
                event,
                child_offset,
                (doc_offset.0 + child_offset.0, doc_offset.1 + child_offset.1),
                false,
            );
        }
        if set_cursor
            && let AppEvent::MouseMoved { x, y } = event
            && self.has_text_edit_at((*x, *y))
        {
            // 指针在编辑框内部时统一用 I 型光标；子页面再往后处理也只影响根布局这一次。
            ctx.set_cursor(Some(CursorKind::IBeam));
        }

        let LayoutState {
            combos,
            calendars,
            color_boxes,
            font_boxes,
            actions,
            lists,
            rails,
            events,
            ..
        } = &mut self.state;

        for combo in combos.values_mut() {
            combo.handle(ctx, event);
        }
        for calendar in calendars.values_mut() {
            calendar.handle(ctx, event);
        }
        for color_box in color_boxes.values_mut() {
            color_box.handle(ctx, event);
            if matches!(event, AppEvent::Moved | AppEvent::Resized { .. }) {
                color_box.reposition(ctx);
            }
        }
        for font_box in font_boxes.values_mut() {
            font_box.handle(ctx, event);
            if matches!(event, AppEvent::Moved | AppEvent::Resized { .. }) {
                font_box.reposition(ctx);
            }
        }

        if let AppEvent::RegionClicked(action) = event
            && let Some((name, index)) = actions.get(action).cloned()
        {
            let list = lists.entry(name.clone()).or_default();
            apply_list_click(list, &name, index, events);
        }

        if let AppEvent::RegionClicked(action) = event
            && let Some((name, index)) = rail_action(action, rails)
            && let Some(rail) = rails.get_mut(&name)
            && rail.selected != index
        {
            rail.selected = index;
            if let Ok(selected_index) = u16::try_from(index) {
                events.push(LayoutEvent::ButtonSlideRailSelectedIndexChanged {
                    name,
                    selected_index,
                });
            }
        }

        for (name, combo) in combos.iter_mut() {
            if let Some(index) = combo.take_changed() {
                events.push(LayoutEvent::ComboChanged {
                    name: name.clone(),
                    index,
                });
            }
            if let Some(text) = combo.take_text_changed() {
                events.push(LayoutEvent::ComboTextChanged {
                    name: name.clone(),
                    text,
                });
            }
        }
        for (name, calendar) in calendars.iter_mut() {
            if let Some(date) = calendar.take_changed() {
                events.push(LayoutEvent::CalendarChanged {
                    name: name.clone(),
                    date,
                });
            }
        }
        for (name, color_box) in color_boxes.iter_mut() {
            if color_box.take_changed() {
                events.push(LayoutEvent::ColorChanged {
                    name: name.clone(),
                    color: color_box.color(),
                });
            }
        }
        for (name, font_box) in font_boxes.iter_mut() {
            if font_box.take_changed() {
                events.push(LayoutEvent::FontChanged {
                    name: name.clone(),
                    selection: font_box.selection(),
                });
            }
        }
    }

    /// 处理一次文件拖放：先找最上层可见的 `active_panel` 子页面，再找当前页面的 `basket`。
    /// `(x, y)` 是本布局坐标系里的窗口 / 内容坐标；命中一个启用的篮子就消费这次拖放。
    fn drop_files_at(&mut self, x: f32, y: f32, paths: &[PathBuf]) -> bool {
        let panel_order = self.state.panel_order.clone();
        for name in panel_order.into_iter().rev() {
            let Some(panel) = self.state.panels.get_mut(&name) else {
                continue;
            };
            if !panel.visible || panel.collapsed || !contains(panel.rect, x, y) {
                continue;
            }
            let child_x = x - panel.rect.x;
            let child_y = y - (panel.rect.y + HEADER_HEIGHT - panel.scroll.offset.get());
            if panel.layout.drop_files_at(child_x, child_y, paths) {
                return true;
            }
        }
        let target = self.state.baskets.iter().find_map(|(name, entry)| {
            let rect = entry.rect.get();
            (!entry.basket.is_disabled()
                && rect.width > 0.0
                && rect.height > 0.0
                && contains(rect, x, y))
            .then(|| name.clone())
        });
        let Some(name) = target else {
            return false;
        };
        let result = self
            .state
            .baskets
            .get_mut(&name)
            .expect("刚才找到的篮子")
            .basket
            .drop_files(paths);
        let events = &mut self.state.events;
        if !result.accepted.is_empty() {
            events.push(LayoutEvent::BasketFilesDropped {
                name: name.clone(),
                files: result.accepted,
            });
        }
        for warning in result.warnings {
            tracing::warn!(basket = %name, path = %warning.path.display(), "{}", warning.message);
            events.push(LayoutEvent::BasketWarning {
                name: name.clone(),
                path: warning.path,
                message: warning.message,
            });
        }
        true
    }

    /// 取走上一轮 `handle` 之后累积的控件事件。
    pub fn take_events(&mut self) -> Vec<LayoutEvent> {
        let mut events = std::mem::take(&mut self.state.events);
        for panel in self.state.panels.values_mut() {
            events.extend(panel.layout.take_events());
        }
        events
    }

    /// 右键编辑框：点在选区内保留选区，否则把光标挪到点击处，再弹编辑菜单。
    fn show_text_menu(&mut self, point: (f32, f32), owner: Option<HWND>) -> bool {
        let Some(owner) = owner else {
            return false;
        };
        let found = self
            .state
            .text_edits
            .iter()
            .find(|(_, state)| {
                state.style.accessibility != TextAccessibility::Disabled
                    && contains(state.geometry.rect.get(), point.0, point.1)
                    && !state.geometry.on_scrollbar(point)
            })
            .map(|(name, _)| name.clone());
        let Some(name) = found else {
            return false;
        };
        self.focus_text(&name);
        if let Some((editor, geometry)) = self.text_edit_target(&name)
            && let Some(content) = geometry.clamped_content_position(point)
            && let Some(cursor) = geometry
                .layout
                .borrow()
                .as_ref()
                .map(|layout| layout.hit_test(&editor.borrow(), content.0, content.1))
        {
            let mut editor = editor.borrow_mut();
            let selection = editor.cursor().selection();
            if selection.is_empty()
                || cursor.caret < selection.start
                || cursor.caret > selection.end
            {
                editor.set_cursor(cloud_ui_text::Cursor::at(cursor.caret));
            }
        }
        let editor = std::rc::Rc::clone(&self.state.text_edits[&name].editor);
        let (can_undo, can_redo, can_cut, can_paste) = {
            let editor = editor.borrow();
            let password = editor.is_password();
            (
                editor.can_undo(),
                editor.can_redo(),
                !password && editor.cursor().has_selection(),
                !password && crate::clipboard::text(owner).is_some(),
            )
        };
        let Some(action) = crate::text_menu::show(
            owner,
            crate::text_menu::TextMenuState {
                can_undo,
                can_redo,
                can_cut,
                can_paste,
            },
        ) else {
            self.state.caret_epoch = Some(Instant::now());
            return true;
        };
        let changed = {
            let mut editor = editor.borrow_mut();
            match action {
                crate::text_menu::TextMenuAction::Undo => editor.undo(),
                crate::text_menu::TextMenuAction::Redo => editor.redo(),
                crate::text_menu::TextMenuAction::Cut => match editor.cut() {
                    Some(text) => {
                        crate::clipboard::set(owner, &text);
                        true
                    }
                    None => false,
                },
                crate::text_menu::TextMenuAction::Copy => {
                    if let Some(text) = editor.copy() {
                        crate::clipboard::set(owner, text);
                    }
                    false
                }
                crate::text_menu::TextMenuAction::Paste => {
                    crate::clipboard::text(owner).is_some_and(|text| editor.paste(&text))
                }
                crate::text_menu::TextMenuAction::SelectAll => {
                    editor.select_all();
                    false
                }
            }
        };
        if changed {
            self.state.events.push(LayoutEvent::TextChanged {
                name,
                text: editor.borrow().text().to_owned(),
            });
        }
        self.state.caret_epoch = Some(Instant::now());
        true
    }

    /// 键盘菜单键 / Shift+F10：在光标处弹出编辑菜单。
    fn show_text_menu_at_caret(&mut self, name: &str, owner: Option<HWND>) -> bool {
        let Some(owner) = owner else {
            return false;
        };
        let Some((_, geometry)) = self.text_edit_target(name) else {
            return false;
        };
        let Some(caret) = geometry.layout.borrow().as_ref().map(|layout| layout.caret) else {
            return false;
        };
        let content = geometry.content.get();
        let point = (
            content.x + caret.x - geometry.scroll_x.get(),
            content.y + caret.y - geometry.scroll.get(),
        );
        self.show_text_menu(point, Some(owner))
    }

    /// 实验性自绘编辑框：鼠标按下时聚焦并按命中位置放光标。
    fn press_text_edit(&mut self, point: (f32, f32), owner: Option<HWND>, shift: bool) {
        let found = self
            .state
            .text_edits
            .iter()
            .find(|(_, state)| {
                state.style.accessibility != TextAccessibility::Disabled
                    && contains(state.geometry.rect.get(), point.0, point.1)
                    && !state.geometry.on_scrollbar(point)
            })
            .map(|(name, _)| name.clone());
        let Some(name) = found else {
            if let Some(previous) = self.state.focused_text.take() {
                self.collapse_selection_on_blur(&previous);
                self.state.caret_epoch = None;
                self.state.events.push(LayoutEvent::TextFocusChanged {
                    name: previous,
                    focused: false,
                });
            }
            self.state.text_drag = None;
            return;
        };
        let was_focused = self.state.focused_text.as_deref() == Some(name.as_str());
        self.focus_text(&name);
        let Some((editor, geometry)) = self.text_edit_target(&name) else {
            return;
        };
        geometry.follow_caret.set(true);
        if let Some(owner) = owner {
            unsafe {
                let _ = SetCapture(owner);
            }
        }
        let Some((x, y)) = geometry.clamped_content_position(point) else {
            return;
        };
        let Some(cursor) = geometry
            .layout
            .borrow()
            .as_ref()
            .map(|layout| layout.hit_test(&editor.borrow(), x, y))
        else {
            return;
        };
        let now = Instant::now();
        let near = self
            .state
            .last_text_click
            .as_ref()
            .is_some_and(|(previous, at, position)| {
                previous == &name
                    && now.duration_since(*at) <= Duration::from_millis(400)
                    && (position.0 - point.0).hypot(position.1 - point.1) < 4.0
            });
        let count = if near {
            self.state.text_click_count.saturating_add(1).min(3)
        } else {
            1
        };
        let shift_extend = shift && was_focused;
        let mut word_anchor = None;
        {
            let mut editor = editor.borrow_mut();
            if shift_extend {
                let anchor = editor.cursor().anchor;
                editor.set_cursor(cloud_ui_text::Cursor::span(anchor, cursor.caret));
            } else if count >= 3 {
                editor.select_all();
            } else {
                editor.set_cursor(cursor);
                if count == 2 {
                    let word = editor.word_at(cursor.caret);
                    if word.start < word.end {
                        word_anchor = Some(word.start);
                    }
                    editor.set_cursor(cloud_ui_text::Cursor::span(word.start, word.end));
                }
            }
        }
        self.state.text_click_count = if shift_extend { 0 } else { count };
        self.state.text_drag = if shift_extend {
            Some(TextDrag {
                name: name.clone(),
                anchor: editor.borrow().cursor().anchor,
                by_word: false,
            })
        } else if count >= 3 {
            None
        } else if count == 2 {
            Some(TextDrag {
                name: name.clone(),
                anchor: word_anchor.unwrap_or(cursor.caret),
                by_word: word_anchor.is_some(),
            })
        } else {
            Some(TextDrag {
                name: name.clone(),
                anchor: editor.borrow().cursor().caret,
                by_word: false,
            })
        };
        self.state.last_text_click = Some((name, now, point));
        self.state.caret_epoch = Some(now);
    }
    fn auto_scroll_text(&mut self, name: &str, point: (f32, f32)) {
        let Some(state) = self.state.text_edits.get(name) else {
            return;
        };
        let content = state.geometry.content.get();
        let step = state
            .geometry
            .layout
            .borrow()
            .as_ref()
            .map_or(16.0, |layout| layout.line_step());
        let mut scroll = state.geometry.scroll.get();
        let mut scroll_x = state.geometry.scroll_x.get();
        if point.1 < content.y {
            scroll -= step;
        } else if point.1 > content.y + content.height {
            scroll += step;
        }
        if point.0 < content.x {
            scroll_x -= 16.0;
        } else if point.0 > content.x + content.width {
            scroll_x += 16.0;
        }
        scroll = scroll.clamp(0.0, state.geometry.scroll_max.get());
        scroll_x = scroll_x.clamp(0.0, state.geometry.scroll_max_x.get());
        if scroll != state.geometry.scroll.get() || scroll_x != state.geometry.scroll_x.get() {
            state.geometry.scroll.set(scroll);
            state.geometry.scroll_x.set(scroll_x);
            state.geometry.follow_caret.set(false);
        }
    }

    fn text_edit_target(
        &self,
        name: &str,
    ) -> Option<(
        std::rc::Rc<std::cell::RefCell<cloud_ui_text::Editor>>,
        std::rc::Rc<crate::view::text_edit::TextGeometry>,
    )> {
        self.state.text_edits.get(name).map(|state| {
            (
                std::rc::Rc::clone(&state.editor),
                std::rc::Rc::clone(&state.geometry),
            )
        })
    }

    /// 失去焦点时按属性决定是否清掉选中文本；光标位置保留。
    fn collapse_selection_on_blur(&mut self, name: &str) {
        let Some(state) = self.state.text_edits.get(name) else {
            return;
        };
        if state.keep_selection_on_blur {
            return;
        }
        let mut editor = state.editor.borrow_mut();
        if editor.cursor().has_selection() {
            let caret = editor.cursor().caret;
            editor.set_cursor(cloud_ui_text::Cursor::at(caret));
        }
    }
    /// 多行编辑框自己处理 Tab；返回 `true` 表示已消费，不再切换焦点。
    fn handle_text_tab(&mut self, shift: bool) -> bool {
        let Some(name) = self.state.focused_text.clone() else {
            return false;
        };
        let Some(entry) = self.state.text_edits.get(&name) else {
            return false;
        };
        if !entry.multiline {
            return false;
        }
        if !entry.style.accessibility.is_editable() {
            return false;
        }
        let function = entry.tab_key_function;
        if function == TabKeyFunction::Focus {
            return false;
        }
        let editor = std::rc::Rc::clone(&entry.editor);
        let geometry = std::rc::Rc::clone(&entry.geometry);
        entry.vertical_goal.set(None);
        geometry.follow_caret.set(true);
        let changed = {
            let mut editor = editor.borrow_mut();
            match function {
                TabKeyFunction::Focus => false,
                TabKeyFunction::Insert => editor.insert("\t"),
                TabKeyFunction::Indent => editor.indent_paragraphs(shift),
            }
        };
        self.state.caret_epoch = Some(Instant::now());
        if changed {
            let text = editor.borrow().text().to_owned();
            self.state
                .events
                .push(LayoutEvent::TextChanged { name, text });
        }
        true
    }

    /// 按本帧编辑框顺序找下一个焦点；只有一个时返回 `None`。
    fn cycle_text_focus(&self, current: &str, back: bool) -> Option<String> {
        let order = &self.state.text_order;
        if order.len() < 2 {
            return None;
        }
        let index = order.iter().position(|item| item == current)?;
        let next = if back {
            (index + order.len() - 1) % order.len()
        } else {
            (index + 1) % order.len()
        };
        let next = order[next].clone();
        (next != current).then_some(next)
    }

    fn focus_text(&mut self, name: &str) {
        if self
            .state
            .text_edits
            .get(name)
            .is_some_and(|state| state.style.accessibility == TextAccessibility::Disabled)
        {
            return;
        }
        if let Some(previous) = self.state.focused_control.take() {
            self.state.events.push(LayoutEvent::FocusChanged {
                name: previous,
                focused: false,
            });
        }
        if self.state.focused_text.as_deref() == Some(name) {
            return;
        }
        if let Some(previous) = self.state.focused_text.replace(name.to_owned()) {
            self.collapse_selection_on_blur(&previous);
            self.state.events.push(LayoutEvent::TextFocusChanged {
                name: previous,
                focused: false,
            });
        }
        self.state.caret_epoch = Some(Instant::now());
        self.state.events.push(LayoutEvent::TextFocusChanged {
            name: name.to_owned(),
            focused: true,
        });
    }

    fn clear_control_focus(&mut self) {
        if let Some(previous) = self.state.focused_control.take() {
            self.state.events.push(LayoutEvent::FocusChanged {
                name: previous,
                focused: false,
            });
        }
    }

    fn focus_control(&mut self, entry: &FocusEntry) {
        if let Some(previous) = self.state.focused_text.take() {
            self.collapse_selection_on_blur(&previous);
            self.state.events.push(LayoutEvent::TextFocusChanged {
                name: previous,
                focused: false,
            });
        }
        if self.state.focused_control.as_deref() == Some(entry.name.as_str()) {
            return;
        }
        if let Some(previous) = self.state.focused_control.replace(entry.name.clone()) {
            self.state.events.push(LayoutEvent::FocusChanged {
                name: previous,
                focused: false,
            });
        }
        self.state.events.push(LayoutEvent::FocusChanged {
            name: entry.name.clone(),
            focused: true,
        });
    }

    /// 按本帧焦点顺序移动；返回是否真的移动了。
    fn cycle_focus(&mut self, back: bool) -> bool {
        let entries = &self.state.focus_order;
        if entries.is_empty() {
            return false;
        }
        let current = self
            .state
            .focused_text
            .as_deref()
            .or(self.state.focused_control.as_deref());
        let next =
            match current.and_then(|name| entries.iter().position(|entry| entry.name == name)) {
                Some(index) if back => (index + entries.len() - 1) % entries.len(),
                Some(index) => (index + 1) % entries.len(),
                None if back => entries.len() - 1,
                None => 0,
            };
        let entry = entries[next].clone();
        if entry.kind == FocusKind::TextEdit {
            self.focus_text(&entry.name);
        } else {
            self.focus_control(&entry);
        }
        true
    }

    /// 把鼠标原始控件事件翻译成统一的 [`LayoutEvent`]。
    fn translate_control_event(&mut self, event: &AppEvent) {
        if let AppEvent::RegionClicked(action) = event
            && let Some((name, index)) = tile_grid_action(action, &self.state.tile_grids)
        {
            self.state
                .events
                .push(LayoutEvent::TileGridClicked { name, index });
        }
        match event {
            AppEvent::RegionClicked(name) if self.state.buttons.contains(name) => {
                self.state
                    .events
                    .push(LayoutEvent::ButtonClicked { name: name.clone() });
            }
            AppEvent::CheckBoxChanged { name, value } => {
                self.state.events.push(LayoutEvent::CheckBoxChanged {
                    name: name.clone(),
                    value: *value,
                });
            }
            AppEvent::SwitchChanged { name, value } => {
                self.state.events.push(LayoutEvent::SwitchChanged {
                    name: name.clone(),
                    value: *value,
                });
            }
            AppEvent::RadioButtonChanged { name, group, value } => {
                let index = match self.state.control_values.get(name) {
                    Some(ControlValue::Radio { index, .. }) => *index,
                    _ => 0,
                };
                self.state.events.push(LayoutEvent::RadioButtonChanged {
                    name: name.clone(),
                    group: group.clone(),
                    index,
                    value: *value,
                });
            }
            AppEvent::SlideRailChanged { name, value } => {
                self.state
                    .events
                    .push(LayoutEvent::NumericSlideRailChanged {
                        name: name.clone(),
                        value: *value,
                    });
            }
            _ => {}
        }
    }

    /// 指针移动 / 离开时更新每个 `tile_grid` 的悬停格；变化时发 `TileGridHovered`。
    fn handle_tile_grid_pointer(&mut self, event: &AppEvent, doc_offset: (f32, f32)) {
        let mut changes: Vec<(String, Option<usize>)> = Vec::new();
        match event {
            AppEvent::MouseMoved { x, y } => {
                let point = (x + doc_offset.0, y + doc_offset.1);
                for (name, entry) in self.state.tile_grids.iter_mut() {
                    let index = entry
                        .geometry
                        .borrow()
                        .iter()
                        .enumerate()
                        .rev()
                        .find(|(_, rect)| contains(**rect, point.0, point.1))
                        .map(|(index, _)| index);
                    if entry.hovered != index {
                        entry.hovered = index;
                        changes.push((name.clone(), index));
                    }
                }
            }
            AppEvent::MouseLeft => {
                for (name, entry) in self.state.tile_grids.iter_mut() {
                    if entry.hovered.take().is_some() {
                        changes.push((name.clone(), None));
                    }
                }
            }
            _ => {}
        }
        for (name, index) in changes {
            self.state
                .events
                .push(LayoutEvent::TileGridHovered { name, index });
        }
    }

    /// 右键松开时命中 `tile_grid` 的格子；命中发 `TileGridSecondaryClicked` 并消费事件。
    fn handle_tile_grid_secondary(&mut self, event: &AppEvent, doc_offset: (f32, f32)) -> bool {
        let AppEvent::MouseButton {
            button: MouseButton::Right,
            pressed: false,
            x,
            y,
        } = event
        else {
            return false;
        };
        let point = (x + doc_offset.0, y + doc_offset.1);
        let hit = self.state.tile_grids.iter().find_map(|(name, entry)| {
            entry
                .geometry
                .borrow()
                .iter()
                .enumerate()
                .rev()
                .find(|(_, rect)| contains(**rect, point.0, point.1))
                .map(|(index, _)| (name.clone(), index))
        });
        let Some((name, index)) = hit else {
            return false;
        };
        self.state
            .events
            .push(LayoutEvent::TileGridSecondaryClicked { name, index });
        true
    }

    fn handle_control_key(&mut self, ctx: &Context, event: &AppEvent) -> bool {
        let AppEvent::Key { vk, pressed: true } = event else {
            return false;
        };
        let Some(name) = self.state.focused_control.clone() else {
            return false;
        };
        let Some(entry) = self
            .state
            .focus_order
            .iter()
            .find(|entry| entry.name == name)
            .cloned()
        else {
            return false;
        };
        match *vk {
            0x20 | 0x0D => {
                self.activate_control(ctx, &entry);
                true
            }
            0x25 | 0x26 => {
                self.step_control(&entry, -1);
                true
            }
            0x27 | 0x28 => {
                self.step_control(&entry, 1);
                true
            }
            _ => false,
        }
    }

    fn activate_control(&mut self, ctx: &Context, entry: &FocusEntry) {
        match entry.kind {
            FocusKind::ComboBox => {
                if let Some(combo) = self.state.combos.get_mut(&entry.name) {
                    let expanded = !combo.is_expanded();
                    combo.handle(
                        ctx,
                        &AppEvent::DropDownButtonChanged {
                            name: entry.name.clone(),
                            expanded,
                        },
                    );
                }
            }
            FocusKind::CalendarBox => {
                if let Some(calendar) = self.state.calendars.get_mut(&entry.name) {
                    let expanded = !calendar.is_expanded();
                    calendar.handle(
                        ctx,
                        &AppEvent::DropDownButtonChanged {
                            name: entry.name.clone(),
                            expanded,
                        },
                    );
                }
            }
            FocusKind::ColorBox => {
                if let Some(color_box) = self.state.color_boxes.get_mut(&entry.name) {
                    let expanded = !color_box.is_expanded();
                    color_box.handle(
                        ctx,
                        &AppEvent::DropDownButtonChanged {
                            name: entry.name.clone(),
                            expanded,
                        },
                    );
                }
            }
            FocusKind::FontBox => {
                if let Some(font_box) = self.state.font_boxes.get_mut(&entry.name) {
                    let expanded = !font_box.is_expanded();
                    font_box.handle(
                        ctx,
                        &AppEvent::DropDownButtonChanged {
                            name: entry.name.clone(),
                            expanded,
                        },
                    );
                }
            }
            FocusKind::Button => {
                self.state.events.push(LayoutEvent::ButtonClicked {
                    name: entry.name.clone(),
                });
                self.state.events.push(LayoutEvent::ControlActivated {
                    name: entry.name.clone(),
                });
            }
            FocusKind::CheckBox => {
                if let Some(ControlValue::CheckBox(value)) =
                    self.state.control_values.get(&entry.name)
                {
                    self.state.events.push(LayoutEvent::CheckBoxChanged {
                        name: entry.name.clone(),
                        value: !*value,
                    });
                }
                self.state.events.push(LayoutEvent::ControlActivated {
                    name: entry.name.clone(),
                });
            }
            FocusKind::Switch => {
                if let Some(ControlValue::Switch(value)) =
                    self.state.control_values.get(&entry.name)
                {
                    self.state.events.push(LayoutEvent::SwitchChanged {
                        name: entry.name.clone(),
                        value: !*value,
                    });
                }
                self.state.events.push(LayoutEvent::ControlActivated {
                    name: entry.name.clone(),
                });
            }
            FocusKind::Radio => {
                let (group, index, value) = match self.state.control_values.get(&entry.name) {
                    Some(ControlValue::Radio {
                        group,
                        index,
                        value,
                    }) => (group.clone(), *index, *value),
                    _ => (entry.group.clone().unwrap_or_default(), 0, false),
                };
                if !value {
                    self.state.events.push(LayoutEvent::RadioButtonChanged {
                        name: entry.name.clone(),
                        group,
                        index,
                        value: true,
                    });
                }
                self.state.events.push(LayoutEvent::ControlActivated {
                    name: entry.name.clone(),
                });
            }
            _ => {
                self.state.events.push(LayoutEvent::ControlActivated {
                    name: entry.name.clone(),
                });
            }
        }
    }

    fn step_control(&mut self, entry: &FocusEntry, delta: i64) {
        match entry.kind {
            FocusKind::NumericSlideRail => {
                if let Some(ControlValue::NumericSlideRail {
                    value,
                    minimum,
                    maximum,
                }) = self.state.control_values.get(&entry.name)
                {
                    let next = (value + delta).clamp(*minimum, *maximum);
                    self.state
                        .events
                        .push(LayoutEvent::NumericSlideRailChanged {
                            name: entry.name.clone(),
                            value: next,
                        });
                }
                self.state.events.push(LayoutEvent::ControlStep {
                    name: entry.name.clone(),
                    delta,
                });
            }
            FocusKind::DropDownButton => {
                self.state.events.push(LayoutEvent::ControlStep {
                    name: entry.name.clone(),
                    delta,
                });
            }
            FocusKind::ButtonSlideRail => {
                let Some(rail) = self.state.rails.get_mut(&entry.name) else {
                    return;
                };
                if rail.list.is_empty() {
                    return;
                }
                let next = if delta < 0 {
                    (rail.selected + rail.list.len() - 1) % rail.list.len()
                } else {
                    (rail.selected + 1) % rail.list.len()
                };
                if next != rail.selected {
                    rail.selected = next;
                    if let Ok(selected_index) = u16::try_from(next) {
                        self.state
                            .events
                            .push(LayoutEvent::ButtonSlideRailSelectedIndexChanged {
                                name: entry.name.clone(),
                                selected_index,
                            });
                    }
                }
            }
            FocusKind::Radio => {
                let Some(group) = &entry.group else {
                    return;
                };
                let same_group: Vec<FocusEntry> = self
                    .state
                    .focus_order
                    .iter()
                    .filter(|candidate| {
                        candidate.kind == FocusKind::Radio
                            && candidate.group.as_deref() == Some(group.as_str())
                    })
                    .cloned()
                    .collect();
                let Some(index) = same_group.iter().position(|item| item.name == entry.name) else {
                    return;
                };
                let next = if delta < 0 {
                    (index + same_group.len() - 1) % same_group.len()
                } else {
                    (index + 1) % same_group.len()
                };
                let next = same_group[next].clone();
                self.focus_control(&next);
                if let Some(ControlValue::Radio { group, index, .. }) =
                    self.state.control_values.get(&next.name)
                {
                    self.state.events.push(LayoutEvent::RadioButtonChanged {
                        name: next.name.clone(),
                        group: group.clone(),
                        index: *index,
                        value: true,
                    });
                }
                self.state
                    .events
                    .push(LayoutEvent::ControlActivated { name: next.name });
            }
            _ => {}
        }
    }

    /// 实验性自绘编辑框：焦点、文本输入与基础编辑键。返回 `true` 表示事件已消费。
    fn handle_self_drawn_text(
        &mut self,
        shift: bool,
        ctrl: bool,
        owner: Option<HWND>,
        offset: (f32, f32),
        event: &AppEvent,
    ) -> bool {
        // 右键菜单在松开时弹：按下时弹会被紧随其后的按钮抬起立即关掉。
        if let AppEvent::MouseButton {
            button: MouseButton::Right,
            pressed: false,
            x,
            y,
        } = event
        {
            let window = (*x + offset.0, *y + offset.1);
            return self.show_text_menu(window, owner);
        }
        if let AppEvent::MouseButton {
            button: MouseButton::Left,
            pressed,
            x,
            y,
        } = event
        {
            let window = (*x + offset.0, *y + offset.1);
            if *pressed {
                self.press_text_edit(window, owner, shift);
            } else {
                let dragging = self.state.text_drag.take().is_some();
                if dragging {
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                }
            }
            return false;
        }
        if let AppEvent::MouseMoved { x, y } = event
            && let Some(drag) = self.state.text_drag.clone()
        {
            let window = (*x + offset.0, *y + offset.1);
            self.auto_scroll_text(&drag.name, window);
            if let Some((editor, geometry)) = self.text_edit_target(&drag.name)
                && let Some(content) = geometry.clamped_content_position(window)
                && let Some(cursor) = geometry
                    .layout
                    .borrow()
                    .as_ref()
                    .map(|layout| layout.hit_test(&editor.borrow(), content.0, content.1))
            {
                geometry.follow_caret.set(true);
                let mut editor = editor.borrow_mut();
                let end = if drag.by_word {
                    let word = editor.word_at(cursor.caret);
                    if cursor.caret >= drag.anchor {
                        word.end.max(cursor.caret)
                    } else {
                        word.start.min(cursor.caret)
                    }
                } else {
                    cursor.caret
                };
                editor.set_cursor(cloud_ui_text::Cursor::span(drag.anchor, end));
                drop(editor);
                self.state.caret_epoch = Some(Instant::now());
            }
            return true;
        }
        if let AppEvent::RegionClicked(name) = event {
            let active_text = self
                .state
                .text_edits
                .get(name)
                .is_some_and(|state| state.style.accessibility != TextAccessibility::Disabled);
            if active_text {
                if self.state.focused_text.as_deref() != Some(name.as_str()) {
                    if let Some(previous) = self.state.focused_text.replace(name.clone()) {
                        self.collapse_selection_on_blur(&previous);
                        self.state.events.push(LayoutEvent::TextFocusChanged {
                            name: previous,
                            focused: false,
                        });
                    }
                    self.state.events.push(LayoutEvent::TextFocusChanged {
                        name: name.clone(),
                        focused: true,
                    });
                }
            } else if let Some(previous) = self.state.focused_text.take() {
                self.collapse_selection_on_blur(&previous);
                self.state.caret_epoch = None;
                self.state.events.push(LayoutEvent::TextFocusChanged {
                    name: previous,
                    focused: false,
                });
            }
            self.sync_text_store();
            return false;
        }
        if let AppEvent::Focused(false) = event {
            if self.state.text_drag.take().is_some() {
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
            if let Some(name) = self.state.focused_text.clone() {
                self.collapse_selection_on_blur(&name);
            }
        }

        let Some(name) = self.state.focused_text.clone() else {
            return false;
        };
        if let AppEvent::Key { vk, pressed: true } = event
            && *vk == 0x09
            && !ctrl
        {
            let Some(next) = self.cycle_text_focus(&name, shift) else {
                return false;
            };
            self.focus_text(&next);
            if let Some(state) = self.state.text_edits.get(&next) {
                state.editor.borrow_mut().select_all();
                state.geometry.follow_caret.set(true);
            }
            self.state.caret_epoch = Some(Instant::now());
            return true;
        }
        if let AppEvent::Key { vk, pressed: true } = event
            && (*vk == 0x5D || (*vk == 0x79 && shift))
        {
            return self.show_text_menu_at_caret(&name, owner);
        }
        if matches!(
            event,
            AppEvent::Key { pressed: true, .. }
                | AppEvent::Text(_)
                | AppEvent::ImePreedit(_)
                | AppEvent::ImeCommit(_)
                | AppEvent::ImeCancel
                | AppEvent::ImeStore { .. }
                | AppEvent::ImeSelection { .. }
        ) && let Some(state) = self.state.text_edits.get(&name)
        {
            state.geometry.follow_caret.set(true);
        }
        let Some(editor) = self
            .state
            .text_edits
            .get(&name)
            .map(|state| std::rc::Rc::clone(&state.editor))
        else {
            return false;
        };
        let mut changed = false;
        let mut consumed = true;
        {
            let mut editor = editor.borrow_mut();
            match event {
                AppEvent::Text(text) => {
                    changed = editor.insert(text);
                }
                AppEvent::Key { vk, pressed: true } => {
                    let vertical = matches!(*vk, 0x21 | 0x22 | 0x26 | 0x28);
                    if !vertical {
                        self.state.text_edits[&name].vertical_goal.set(None);
                    }
                    match *vk {
                        0x08 if ctrl => changed = editor.delete_word_left(),
                        0x08 => changed = editor.backspace(),
                        0x2E if ctrl => changed = editor.delete_word_right(),
                        0x2E if shift => {
                            if let Some(text) = editor.cut() {
                                if let Some(owner) = owner {
                                    crate::clipboard::set(owner, &text);
                                }
                                changed = true;
                            }
                        }
                        0x2E => changed = editor.delete(),
                        0x0D if self.state.text_edits[&name].multiline => {
                            changed = editor.insert("\n");
                        }
                        0x25 | 0x27 => {
                            let right = *vk == 0x27;
                            let rtl = self.state.text_edits[&name]
                                .geometry
                                .layout
                                .borrow()
                                .as_ref()
                                .is_some_and(|layout| layout.line_is_rtl(layout.caret_line()));
                            editor.move_horizontal(if rtl { !right } else { right }, ctrl, shift);
                        }
                        0x24 if ctrl => editor.move_to(0, shift),
                        0x23 if ctrl => {
                            let len = editor.text().len();
                            editor.move_to(len, shift);
                        }
                        0x24 | 0x23 => {
                            let state = &self.state.text_edits[&name];
                            if let Some(layout) = state.geometry.layout.borrow().as_ref() {
                                let cursor = if *vk == 0x24 {
                                    layout.line_home_cursor(&editor, shift)
                                } else {
                                    layout.line_end_cursor(&editor, shift)
                                };
                                editor.set_cursor(cursor);
                            } else if *vk == 0x24 {
                                editor.move_to(0, shift);
                            } else {
                                let len = editor.text().len();
                                editor.move_to(len, shift);
                            }
                        }
                        0x26 | 0x28 | 0x21 | 0x22 => {
                            let state = &self.state.text_edits[&name];
                            if let Some(layout) = state.geometry.layout.borrow().as_ref() {
                                let goal = state.vertical_goal.get().unwrap_or(layout.caret.x);
                                let line = layout.caret_line();
                                let step = (*vk == 0x21 || *vk == 0x22).then(|| {
                                    (state.geometry.content.get().height / layout.line_step())
                                        .floor()
                                        .max(1.0) as usize
                                });
                                let target = if *vk == 0x26 {
                                    line.saturating_sub(1)
                                } else if *vk == 0x28 {
                                    (line + 1).min(layout.lines.len().saturating_sub(1))
                                } else if *vk == 0x21 {
                                    line.saturating_sub(step.unwrap_or(1))
                                } else {
                                    (line + step.unwrap_or(1))
                                        .min(layout.lines.len().saturating_sub(1))
                                };
                                let cursor = layout.vertical_cursor(&editor, target, goal, shift);
                                editor.set_cursor(cursor);
                                state.vertical_goal.set(Some(goal));
                            }
                        }
                        0x2D if ctrl => {
                            if let Some(text) = editor.copy().map(str::to_owned)
                                && let Some(owner) = owner
                            {
                                crate::clipboard::set(owner, &text);
                            }
                        }
                        0x2D if shift => {
                            if let Some(owner) = owner
                                && let Some(text) = crate::clipboard::text(owner)
                            {
                                changed = editor.paste(&text);
                            }
                        }
                        0x41 if ctrl => editor.select_all(),
                        0x43 if ctrl => {
                            if let Some(text) = editor.copy().map(str::to_owned)
                                && let Some(owner) = owner
                            {
                                crate::clipboard::set(owner, &text);
                            }
                        }
                        0x58 if ctrl => {
                            if let Some(text) = editor.cut() {
                                if let Some(owner) = owner {
                                    crate::clipboard::set(owner, &text);
                                }
                                changed = true;
                            }
                        }
                        0x56 if ctrl => {
                            if let Some(owner) = owner
                                && let Some(text) = crate::clipboard::text(owner)
                            {
                                changed = editor.paste(&text);
                            }
                        }
                        0x5A if ctrl && shift => changed = editor.redo(),
                        0x5A if ctrl => changed = editor.undo(),
                        0x59 if ctrl => changed = editor.redo(),
                        _ => consumed = false,
                    }
                }
                AppEvent::ImePreedit(text) => {
                    // IMM32 交给我们的组合串：先删掉上一版组合串，再当正文插到光标处。
                    // 这样组合串会参与排版，后面的字不会和它重叠。
                    let state = self
                        .state
                        .text_edits
                        .get_mut(&name)
                        .expect("焦点编辑框一定存在");
                    if let Some(range) = state.preedit.take() {
                        editor.set_cursor(cloud_ui_text::Cursor::span(range.start, range.end));
                        editor.delete();
                    }
                    if text.is_empty() {
                        changed = true;
                    } else {
                        let at = editor.cursor().caret;
                        if editor.insert(text) {
                            let end = editor.cursor().caret;
                            state.preedit = Some(at..end);
                            changed = true;
                        }
                    }
                    self.state.events.push(LayoutEvent::TextPreedit {
                        name: name.clone(),
                        text: text.clone(),
                    });
                }
                AppEvent::ImeCommit(text) => {
                    // 组合串被最终文本替换。
                    if let Some(state) = self.state.text_edits.get_mut(&name)
                        && let Some(range) = state.preedit.take()
                    {
                        editor.set_cursor(cloud_ui_text::Cursor::span(range.start, range.end));
                        editor.delete();
                        editor.set_cursor(cloud_ui_text::Cursor::at(range.start));
                    }
                    if !text.is_empty() {
                        changed = editor.insert(text) || changed;
                    }
                }
                AppEvent::ImeStore {
                    name: target,
                    text,
                    anchor,
                    caret,
                } if *target == name
                    && !self.state.text_edits[&name]
                        .style
                        .accessibility
                        .is_read_only() =>
                {
                    changed = editor.set_text(text);
                    if let Some(state) = self.state.text_edits.get_mut(&name) {
                        state.preedit = None;
                    }
                    // 事件里的偏移已经是 UTF-8 字节，直接用。
                    editor.set_cursor(cloud_ui_text::Cursor::span(*anchor, *caret));
                }
                AppEvent::ImeSelection {
                    name: target,
                    anchor,
                    caret,
                } if *target == name => {
                    let text = editor.text().to_owned();
                    let max = text.len();
                    let anchor = (*anchor).min(max);
                    let caret = (*caret).min(max);
                    editor.set_cursor(cloud_ui_text::Cursor::span(anchor, caret));
                }
                AppEvent::ImeCancel => {
                    // 取消组合：删掉当正文插进去的组合串。
                    if let Some(state) = self.state.text_edits.get_mut(&name)
                        && let Some(range) = state.preedit.take()
                    {
                        editor.set_cursor(cloud_ui_text::Cursor::span(range.start, range.end));
                        changed = editor.delete();
                    }
                }
                _ => consumed = false,
            }
        }
        if changed {
            self.state.events.push(LayoutEvent::TextChanged {
                name,
                text: editor.borrow().text().to_owned(),
            });
        }
        if consumed {
            self.state.caret_epoch = Some(Instant::now());
        }
        consumed
    }

    fn handle_active_panels(&mut self, ctx: &Context, event: &AppEvent, set_cursor: bool) {
        match event {
            AppEvent::MouseButton {
                button: MouseButton::Left,
                pressed,
                x,
                y,
            } => {
                if *pressed {
                    self.start_panel_press(*x, *y);
                } else {
                    self.finish_panel_press_at(Some((*x, *y)));
                }
            }
            AppEvent::MouseMoved { x, y } => {
                self.move_panel(*x, *y);
                let cursor = self.panel_cursor(*x, *y);
                if cursor.is_some() || set_cursor {
                    ctx.set_cursor(cursor);
                }
            }
            AppEvent::MouseLeft => {
                if set_cursor {
                    ctx.set_cursor(None);
                }
            }
            AppEvent::Resized { width, height } => {
                self.host_size = (*width, *height);
                self.clamp_all_panels();
            }
            _ => {}
        }
    }

    /// 指针在面板四边 / 四角时返回对应的缩放光标。
    fn panel_cursor(&self, x: f32, y: f32) -> Option<CursorKind> {
        if let Some(panel) = self
            .state
            .panels
            .values()
            .find(|panel| panel.visible && panel.resize.is_some())
        {
            let edges = panel
                .resize
                .as_ref()
                .map(|resize| resize.edges)
                .unwrap_or(ResizeEdges {
                    left: false,
                    right: false,
                    top: false,
                    bottom: false,
                });
            return Some(edge_cursor(edges));
        }
        let panel = self.state.panel_order.iter().rev().find_map(|name| {
            let panel = self.state.panels.get(name)?;
            (panel.visible && contains(panel.rect, x, y)).then_some(panel)
        })?;
        if panel.collapsed {
            return None;
        }
        let edges = resize_edges(panel.rect, x, y);
        if !(edges.left || edges.right || edges.top || edges.bottom) {
            return None;
        }
        Some(edge_cursor(edges))
    }

    fn start_panel_press(&mut self, x: f32, y: f32) {
        let found = self
            .state
            .panel_order
            .iter()
            .rev()
            .find(|name| {
                self.state
                    .panels
                    .get(*name)
                    .is_some_and(|panel| panel.visible && contains(panel.rect, x, y))
            })
            .cloned();
        let Some(name) = found else {
            self.state.focused_panel = None;
            for panel in self.state.panels.values_mut() {
                panel.press = None;
            }
            return;
        };
        let already_top = self
            .state
            .panel_order
            .last()
            .is_some_and(|last| last == &name);
        self.state.panel_order.retain(|other| other != &name);
        self.state.panel_order.push(name.clone());
        self.state.focused_panel = Some(name.clone());
        if !already_top {
            self.state
                .events
                .push(LayoutEvent::ActivePanelLayerChanged { name: name.clone() });
        }
        let Some(panel) = self.state.panels.get_mut(&name) else {
            return;
        };
        panel.press = None;
        panel.drag = None;
        panel.resize = None;
        panel.animation = None;
        panel.fade_started = None;
        panel.content_ready = true;
        if panel.collapsed {
            panel.press = Some(PanelPress {
                start: (x, y),
                mode: PanelPressMode::Capsule,
            });
            return;
        }
        if contains(collapse_button_rect(panel.rect), x, y) {
            panel.press = Some(PanelPress {
                start: (x, y),
                mode: PanelPressMode::Collapse,
            });
            return;
        }
        let edges = resize_edges(panel.rect, x, y);
        if edges.left || edges.right || edges.top || edges.bottom {
            panel.resize = Some(PanelResize {
                start: (x, y),
                origin: panel.rect,
                edges,
            });
            return;
        }
        if y < panel.rect.y + HEADER_HEIGHT {
            panel.press = Some(PanelPress {
                start: (x, y),
                mode: PanelPressMode::Header,
            });
        }
    }

    fn move_panel(&mut self, x: f32, y: f32) {
        let host = self.host_size;
        let Some(name) = self
            .state
            .panels
            .iter()
            .find(|(_, panel)| {
                panel.drag.is_some() || panel.resize.is_some() || panel.press.is_some()
            })
            .map(|(name, _)| name.clone())
        else {
            return;
        };
        let others: Vec<Rect> = self
            .state
            .panels
            .iter()
            .filter(|(other, panel)| panel.visible && other.as_str() != name)
            .map(|(_, panel)| panel.visual_rect(Instant::now()))
            .collect();
        let Some(panel) = self.state.panels.get_mut(&name) else {
            return;
        };
        if !panel.visible {
            panel.press = None;
            panel.drag = None;
            panel.resize = None;
            return;
        }
        if let Some(resize) = panel.resize.as_ref() {
            let origin = resize.origin;
            let start = resize.start;
            let edges = resize.edges;
            panel.rect =
                resize_panel_rect(origin, start, (x, y), edges, PanelLimits::of(panel, host));
            return;
        }
        if let Some(drag) = panel.drag.as_ref() {
            let start = drag.start;
            let origin = drag.origin;
            panel.rect = snap_position(
                clamp_position(
                    Rect::new(
                        origin.0 + (x - start.0),
                        origin.1 + (y - start.1),
                        panel.rect.width,
                        panel.rect.height,
                    ),
                    host,
                ),
                host,
                &others,
            );
            return;
        }
        let Some(press) = panel.press.as_ref() else {
            return;
        };
        if press.mode == PanelPressMode::Collapse {
            return;
        }
        if (x - press.start.0).hypot(y - press.start.1) < DRAG_THRESHOLD {
            return;
        }
        let start = press.start;
        let origin = (panel.rect.x, panel.rect.y);
        panel.press = None;
        panel.drag = Some(PanelDrag {
            start,
            origin,
            moved: true,
        });
        panel.rect = snap_position(
            clamp_position(
                Rect::new(
                    origin.0 + (x - start.0),
                    origin.1 + (y - start.1),
                    panel.rect.width,
                    panel.rect.height,
                ),
                host,
            ),
            host,
            &others,
        );
    }

    #[cfg(test)]
    fn finish_panel_press(&mut self) {
        self.finish_panel_press_at(None);
    }

    fn finish_panel_press_at(&mut self, point: Option<(f32, f32)>) {
        let host = self.host_size;
        let mut changed = Vec::new();
        let mut toggles = Vec::new();
        for (name, panel) in self.state.panels.iter_mut() {
            if let Some(drag) = panel.drag.take()
                && drag.moved
            {
                if let Some(point) = point
                    && (point.0 - drag.start.0).hypot(point.1 - drag.start.1) >= DOCK_MIN_TRAVEL
                    && let Some(docked) = dock_rect(host, point)
                {
                    let old = panel.rect;
                    panel.rect = clamp_panel_rect(docked, PanelLimits::of(panel, host));
                    panel.expanded_size = (panel.rect.width, panel.rect.height);
                    start_panel_animation(panel, old, false, false);
                }
                changed.push((name.clone(), panel.rect, panel.collapsed));
            }
            if panel.resize.take().is_some() {
                changed.push((name.clone(), panel.rect, panel.collapsed));
            }
            if let Some(press) = panel.press.take() {
                match press.mode {
                    PanelPressMode::Capsule => toggles.push((name.clone(), false)),
                    PanelPressMode::Collapse => toggles.push((name.clone(), true)),
                    PanelPressMode::Header => {}
                }
            }
        }
        for (name, rect, collapsed) in changed {
            self.state
                .events
                .push(panel_changed_event(&name, rect, collapsed));
        }
        for (name, collapsed) in toggles {
            self.toggle_collapsed(&name, collapsed, true);
        }
    }

    fn toggle_collapsed(&mut self, name: &str, collapsed: bool, animate: bool) {
        let host = self.host_size;
        let Some(panel) = self.state.panels.get_mut(name) else {
            return;
        };
        if panel.collapsed == collapsed {
            return;
        }
        let old_rect = panel.rect;
        panel.fade_started = None;
        if collapsed {
            panel.expanded_size = (panel.rect.width, panel.rect.height);
            panel.rect = Rect::new(
                panel.rect.x,
                panel.rect.y,
                COLLAPSED_WIDTH,
                COLLAPSED_HEIGHT,
            );
            panel.collapsed = true;
            panel.rect = clamp_position(panel.rect, host);
        } else {
            panel.rect = Rect::new(
                panel.rect.x,
                panel.rect.y,
                panel.expanded_size.0,
                panel.expanded_size.1,
            );
            panel.collapsed = false;
            panel.rect = clamp_panel_rect(panel.rect, PanelLimits::of(panel, host));
        }
        if animate {
            if collapsed {
                panel.scroll_restore = Some(panel.scroll.offset.get());
            } else {
                panel.scroll_restore = None;
                // 展开动画只画外框，动画结束再构建子页面内容。
                panel.content_ready = false;
            }
            start_panel_animation(panel, old_rect, collapsed, !collapsed);
        } else {
            panel.animation = None;
            panel.scroll_restore = None;
            panel.content_ready = !collapsed;
        }
        let rect = panel.rect;
        let collapsed = panel.collapsed;
        self.state
            .events
            .push(panel_changed_event(name, rect, collapsed));
    }

    fn clamp_all_panels(&mut self) {
        let host = self.host_size;
        for panel in self.state.panels.values_mut() {
            if panel.collapsed {
                panel.rect = clamp_position(panel.rect, host);
            } else {
                panel.rect = clamp_panel_rect(panel.rect, PanelLimits::of(panel, host));
            }
        }
    }

    /// ActivePanel 当前可见矩形。
    pub fn active_panel_rect(&self, name: &str) -> Option<(f32, f32, f32, f32)> {
        self.state.panels.get(&self.qualified(name)).map(|panel| {
            (
                panel.rect.x,
                panel.rect.y,
                panel.rect.width,
                panel.rect.height,
            )
        })
    }

    /// 设置 ActivePanel 当前矩形；展开状态下同时更新展开尺寸。
    pub fn set_active_panel_rect(&mut self, name: &str, rect: (f32, f32, f32, f32)) -> bool {
        let host = self.host_size;
        let Some(panel) = self.state.panels.get_mut(&self.qualified(name)) else {
            return false;
        };
        panel.animation = None;
        panel.fade_started = None;
        panel.content_ready = !panel.collapsed;
        if panel.collapsed {
            panel.expanded_size = (rect.2.max(1.0), rect.3.max(1.0));
            panel.rect = clamp_position(
                Rect::new(rect.0, rect.1, COLLAPSED_WIDTH, COLLAPSED_HEIGHT),
                host,
            );
        } else {
            panel.rect = clamp_panel_rect(
                Rect::new(rect.0, rect.1, rect.2.max(1.0), rect.3.max(1.0)),
                PanelLimits::of(panel, host),
            );
            panel.expanded_size = (panel.rect.width, panel.rect.height);
        }
        true
    }

    /// ActivePanel 是否处于收缩状态。
    pub fn active_panel_collapsed(&self, name: &str) -> Option<bool> {
        self.state
            .panels
            .get(&self.qualified(name))
            .map(|panel| panel.collapsed)
    }

    /// 设置 ActivePanel 的收缩状态。
    pub fn set_active_panel_collapsed(&mut self, name: &str, collapsed: bool) -> bool {
        let name = self.qualified(name);
        if !self.state.panels.contains_key(&name) {
            return false;
        }
        self.toggle_collapsed(&name, collapsed, false);
        true
    }

    /// ActivePanel 当前是否可见（标题栏关闭按钮会把它置为不可见）。
    pub fn active_panel_visible(&self, name: &str) -> Option<bool> {
        self.state
            .panels
            .get(&self.qualified(name))
            .map(|panel| panel.visible)
    }

    /// 显示 / 隐藏 ActivePanel；隐藏时保留位置、尺寸与子页面状态。
    pub fn set_active_panel_visible(&mut self, name: &str, visible: bool) -> bool {
        let name = self.qualified(name);
        let Some(panel) = self.state.panels.get_mut(&name) else {
            return false;
        };
        panel.visible = visible;
        panel.press = None;
        panel.drag = None;
        panel.resize = None;
        panel.animation = None;
        panel.fade_started = None;
        panel.content_ready = !panel.collapsed;
        if !visible && self.state.focused_panel.as_deref() == Some(name.as_str()) {
            self.state.focused_panel = None;
        }
        true
    }

    /// 删除一个 ActivePanel；面板不存在时返回 `false`。
    pub fn remove_active_panel(&mut self, name: &str) -> bool {
        let name = self.qualified(name);
        if self.state.panels.remove(&name).is_none() {
            return false;
        }
        self.state.panel_order.retain(|other| other != &name);
        if self.state.focused_panel.as_deref() == Some(name.as_str()) {
            self.state.focused_panel = None;
        }
        true
    }

    /// 运行时新增一个 ActivePanel；`src` 按当前布局的根重新解析。
    pub fn add_active_panel(&mut self, options: ActivePanelOptions) -> Result<(), LayoutError> {
        let spec = options.into_spec();
        let key = self.qualified(&spec.name);
        if self.state.panels.contains_key(&key) {
            return Err(LayoutError::new(format!(
                "active_panel {} 已存在",
                spec.name
            )));
        }
        let state = self.panel_state_from_spec(&spec)?;
        self.state.panels.insert(key.clone(), state);
        self.state.panel_order.push(key);
        Ok(())
    }

    /// 取面板内部的子页面 AppLayout；应用用它按本地名字读写子页面控件。
    pub fn subpage(&self, name: &str) -> Option<&AppLayout> {
        self.state
            .panels
            .get(&self.qualified(name))
            .map(|panel| panel.layout.as_ref())
    }

    /// 取面板内部的子页面 AppLayout（可变）。
    pub fn subpage_mut(&mut self, name: &str) -> Option<&mut AppLayout> {
        let name = self.qualified(name);
        self.state
            .panels
            .get_mut(&name)
            .map(|panel| panel.layout.as_mut())
    }

    /// 导出面板层级与几何快照；可直接序列化保存。
    pub fn panel_snapshot(&self) -> PanelLayoutSnapshot {
        let mut snapshot = PanelLayoutSnapshot {
            order: self.state.panel_order.clone(),
            ..PanelLayoutSnapshot::default()
        };
        for (name, panel) in &self.state.panels {
            snapshot.panels.insert(
                name.clone(),
                PanelSnapshot {
                    x: panel.rect.x,
                    y: panel.rect.y,
                    width: panel.expanded_size.0,
                    height: panel.expanded_size.1,
                    collapsed: panel.collapsed,
                    visible: panel.visible,
                },
            );
            snapshot
                .subpages
                .insert(name.clone(), panel.layout.panel_snapshot());
        }
        snapshot
    }

    /// 应用面板快照；只处理当前仍然存在的面板，未知名字忽略。
    pub fn apply_panel_snapshot(&mut self, snapshot: &PanelLayoutSnapshot) {
        let host = self.host_size;
        for (name, panel) in self.state.panels.iter_mut() {
            if let Some(saved) = snapshot.panels.get(name) {
                panel.animation = None;
                panel.press = None;
                panel.drag = None;
                panel.resize = None;
                panel.expanded_size = (saved.width.max(1.0), saved.height.max(1.0));
                panel.collapsed = saved.collapsed;
                panel.visible = saved.visible;
                panel.content_ready = !saved.collapsed;
                panel.fade_started = None;
                panel.rect = if saved.collapsed {
                    clamp_position(
                        Rect::new(saved.x, saved.y, COLLAPSED_WIDTH, COLLAPSED_HEIGHT),
                        host,
                    )
                } else {
                    clamp_panel_rect(
                        Rect::new(
                            saved.x,
                            saved.y,
                            panel.expanded_size.0,
                            panel.expanded_size.1,
                        ),
                        PanelLimits::of(panel, host),
                    )
                };
            }
            if let Some(sub) = snapshot.subpages.get(name) {
                panel.layout.apply_panel_snapshot(sub);
            }
        }
        let mut order = Vec::with_capacity(self.state.panel_order.len());
        for name in &snapshot.order {
            if self.state.panels.contains_key(name) && !order.contains(name) {
                order.push(name.clone());
            }
        }
        for name in &self.state.panel_order {
            if !order.contains(name) {
                order.push(name.clone());
            }
        }
        self.state.panel_order = order;
        self.state.focused_panel = None;
    }

    fn qualified(&self, name: &str) -> String {
        if name.starts_with(&self.prefix) {
            name.to_owned()
        } else {
            format!("{}{}", self.prefix, name)
        }
    }

    /// 严格校验 `data` 是否覆盖所有 `{{path}}` 绑定，且类型匹配。
    ///
    /// 文本绑定要求字符串，bool 绑定要求布尔值，数字绑定要求数字；缺失也报错。
    /// `build` 在 debug 构建里会做同样校验并断言；启动 / 测试可显式调用它拿到完整错误列表。
    pub fn validate_data(&self, data: &Value) -> Result<(), Vec<BindingError>> {
        let mut seen = HashSet::new();
        let mut errors = Vec::new();
        for binding in &self.bindings {
            if !seen.insert((binding.path.as_str(), binding.kind)) {
                continue;
            }
            let Some(value) = lookup_value(data, &binding.path) else {
                errors.push(BindingError {
                    path: binding.path.clone(),
                    expected: binding.kind.label(),
                    actual: "缺失".to_owned(),
                    location: binding.location.clone(),
                });
                continue;
            };
            let matches = match binding.kind {
                BindingKind::Text => matches!(value, Value::String(_)),
                BindingKind::Bool => matches!(value, Value::Bool(_)),
                BindingKind::Number => matches!(value, Value::Number(_)),
                BindingKind::Color => color_value_is_valid(value),
                BindingKind::Accessibility => value
                    .as_str()
                    .and_then(TextAccessibility::from_name)
                    .is_some(),
                BindingKind::LoadingBarStyle => value
                    .as_str()
                    .and_then(LoadingBarStyle::from_name)
                    .is_some(),
                BindingKind::ListItems => list_items_value_is_valid(value),
                BindingKind::ComboItems => string_array_value_is_valid(value),
                BindingKind::TableCells => table_cells_value_is_valid(value),
                BindingKind::TableRows => table_rows_value_is_valid(value),
                BindingKind::TableData => table_data_value_is_valid(value),
                BindingKind::TileItems => tile_items_value_is_valid(value),
            };
            if !matches {
                let actual = if matches!(
                    binding.kind,
                    BindingKind::ListItems
                        | BindingKind::ComboItems
                        | BindingKind::TableCells
                        | BindingKind::TableRows
                        | BindingKind::TableData
                        | BindingKind::TileItems
                ) && value.is_array()
                {
                    "数组元素类型不符".to_owned()
                } else {
                    value_type(value).to_owned()
                };
                errors.push(BindingError {
                    path: binding.path.clone(),
                    expected: binding.kind.label(),
                    actual,
                    location: binding.location.clone(),
                });
            }
        }
        for panel in self.state.panels.values() {
            if let Err(sub_errors) = panel.layout.validate_data(data) {
                errors.extend(sub_errors);
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    /// 是否有下拉框 / 日历的辅助窗口开着。
    pub fn popup_open(&self) -> bool {
        self.state.combos.values().any(ComboBox::is_expanded)
            || self.state.calendars.values().any(CalendarBox::is_expanded)
            || self
                .state
                .color_boxes
                .values()
                .any(QuickColorBox::is_expanded)
            || self
                .state
                .font_boxes
                .values()
                .any(QuickFontBox::is_expanded)
            || self
                .state
                .panels
                .values()
                .any(|panel| panel.layout.popup_open())
    }

    /// 收起所有辅助窗口（下拉列表、日历、颜色 / 字体面板）。
    pub fn close_popups(&mut self) {
        for combo in self.state.combos.values_mut() {
            combo.close();
        }
        for calendar in self.state.calendars.values_mut() {
            calendar.close();
        }
        for color_box in self.state.color_boxes.values_mut() {
            color_box.close();
        }
        for font_box in self.state.font_boxes.values_mut() {
            font_box.close();
        }
        for panel in self.state.panels.values_mut() {
            panel.layout.close_popups();
        }
    }

    /// `list_box` 当前选中的第一个行；控件还没建出来时为 `None`。
    ///
    /// 复选模式请用 [`Self::list_selected_indices`] 取完整集合。
    pub fn list_selected(&self, name: &str) -> Option<usize> {
        self.state
            .lists
            .get(&self.qualified(name))
            .and_then(|list| list.selected.first().copied())
    }

    /// `list_box` 当前选中的全部行（已排序）；控件还没建出来时为 `None`。
    pub fn list_selected_indices(&self, name: &str) -> Option<&[usize]> {
        self.state
            .lists
            .get(&self.qualified(name))
            .map(|list| list.selected.as_slice())
    }

    /// `button_slide_rail` 当前选中项序号（只读）。
    pub fn button_slide_rail_selected_index(&self, name: &str) -> Option<u16> {
        self.state
            .rails
            .get(&self.qualified(name))
            .and_then(|rail| u16::try_from(rail.selected).ok())
    }

    /// `button_slide_rail` 当前选中项文本（只读）。
    pub fn button_slide_rail_selected_item(&self, name: &str) -> Option<String> {
        self.state
            .rails
            .get(&self.qualified(name))
            .and_then(|rail| rail.list.get(rail.selected))
            .cloned()
    }

    /// 滚轮切换按钮滑轨：`delta < 0` 上一项，`delta > 0` 下一项。
    fn wheel_button_slide_rail(&mut self, name: &str, delta: i32) {
        let Some(rail) = self.state.rails.get_mut(name) else {
            return;
        };
        let count = rail.list.len();
        if count == 0 {
            return;
        }
        let next = if delta < 0 {
            rail.selected.saturating_sub(1)
        } else if delta > 0 {
            (rail.selected + 1).min(count - 1)
        } else {
            return;
        };
        if next == rail.selected {
            return;
        }
        rail.selected = next;
        if let Ok(selected_index) = u16::try_from(next) {
            self.state
                .events
                .push(LayoutEvent::ButtonSlideRailSelectedIndexChanged {
                    name: name.to_owned(),
                    selected_index,
                });
        }
    }

    /// 把焦点移到指定控件；找不到或控件禁用时返回 `false`。
    ///
    /// `name` 可以写不带前缀的名字，内部会按当前子页面前缀取一次。
    pub fn focus(&mut self, name: &str) -> bool {
        let qualified = self.qualified(name);
        let text_name = if self.state.text_edits.contains_key(name) {
            Some(name.to_owned())
        } else if self.state.text_edits.contains_key(&qualified) {
            Some(qualified.clone())
        } else {
            None
        };
        if let Some(text_name) = text_name {
            if self
                .state
                .text_edits
                .get(&text_name)
                .is_some_and(|state| state.style.accessibility == TextAccessibility::Disabled)
            {
                return false;
            }
            self.focus_text(&text_name);
            return true;
        }
        let entry = self
            .state
            .focus_order
            .iter()
            .find(|entry| entry.name == name || entry.name == qualified)
            .cloned();
        if let Some(entry) = entry {
            self.focus_control(&entry);
            true
        } else {
            false
        }
    }

    /// 取消一个自绘编辑框的选区，光标收到选区末端；找不到时返回 `false`。
    pub fn clear_text_selection(&mut self, name: &str) -> bool {
        let Some(key) = self.text_edit_key(name) else {
            return false;
        };
        let Some(state) = self.state.text_edits.get(&key) else {
            return false;
        };
        let end = state.editor.borrow().cursor().selection().end;
        state
            .editor
            .borrow_mut()
            .set_cursor(cloud_ui_text::Cursor::at(end));
        state.geometry.follow_caret.set(true);
        self.state.caret_epoch = Some(Instant::now());
        true
    }

    /// 选中一个自绘编辑框的全部内容；搭配 [`Self::focus`] 在打开编辑窗口时用。
    pub fn select_all_text(&mut self, name: &str) -> bool {
        let qualified = self.qualified(name);
        let key = if self.state.text_edits.contains_key(name) {
            name.to_owned()
        } else if self.state.text_edits.contains_key(&qualified) {
            qualified
        } else {
            return false;
        };
        let Some(state) = self.state.text_edits.get(&key) else {
            return false;
        };
        state.editor.borrow_mut().select_all();
        state.geometry.follow_caret.set(true);
        self.state.caret_epoch = Some(Instant::now());
        true
    }

    /// 清掉当前焦点（文本编辑框和普通控件），并广播失焦事件。
    pub fn blur(&mut self) {
        if let Some(previous) = self.state.focused_text.take() {
            self.collapse_selection_on_blur(&previous);
            self.state.caret_epoch = None;
            self.state.text_drag = None;
            self.state.events.push(LayoutEvent::TextFocusChanged {
                name: previous,
                focused: false,
            });
        }
        if let Some(previous) = self.state.focused_control.take() {
            self.state.events.push(LayoutEvent::FocusChanged {
                name: previous,
                focused: false,
            });
        }
        for panel in self.state.panels.values_mut() {
            panel.layout.blur();
        }
    }

    /// 文本编辑框的当前文本；找不到时 `None`。
    pub fn text(&self, name: &str) -> Option<String> {
        let key = self.text_edit_key(name)?;
        let state = self.state.text_edits.get(&key)?;
        Some(state.editor.borrow().text().to_owned())
    }

    /// 直接设置文本编辑框的文本（不经过用户编辑，光标放到末尾）；找不到 / 文本不合法返回 `false`。
    pub fn set_text(&mut self, name: &str, text: &str) -> bool {
        let Some(key) = self.text_edit_key(name) else {
            return false;
        };
        let Some(state) = self.state.text_edits.get_mut(&key) else {
            return false;
        };
        let actual = {
            let mut editor = state.editor.borrow_mut();
            editor.set_text(text);
            editor.text().to_owned()
        };
        if actual != text && actual != text.trim() {
            return false;
        }
        {
            let mut editor = state.editor.borrow_mut();
            editor.set_cursor(cloud_ui_text::Cursor::at(actual.len()));
        }
        state.geometry.follow_caret.set(true);
        self.state.caret_epoch = Some(Instant::now());
        true
    }

    fn text_edit_key(&self, name: &str) -> Option<String> {
        let qualified = self.qualified(name);
        if self.state.text_edits.contains_key(name) {
            Some(name.to_owned())
        } else if self.state.text_edits.contains_key(&qualified) {
            Some(qualified)
        } else {
            None
        }
    }

    /// `list_box` 当前的标题列表；找不到 / 还没建出来时 `None`。
    pub fn list_items(&self, name: &str) -> Option<Vec<String>> {
        let qualified = self.qualified(name);
        let key = if self.state.lists.contains_key(name) {
            name
        } else {
            qualified.as_str()
        };
        self.state
            .list_overrides
            .get(key)
            .or_else(|| self.state.list_cache.get(key))
            .map(|items| items.iter().map(|item| item.title.clone()).collect())
    }

    /// 运行时替换一个 `list_box` 的行（只保留标题）；找不到时 `false`。
    pub fn set_list_items(&mut self, name: &str, items: Vec<String>) -> bool {
        let qualified = self.qualified(name);
        let key = if self.state.lists.contains_key(name) {
            name.to_owned()
        } else if self.state.lists.contains_key(&qualified) {
            qualified
        } else {
            return false;
        };
        let rows = items
            .into_iter()
            .enumerate()
            .map(|(index, title)| ListItemSpec {
                title,
                detail: None,
                action: Some(list_action(&key, index)),
            })
            .collect::<Vec<_>>();
        self.state.actions.retain(|_, (list, _)| list != &key);
        for index in 0..rows.len() {
            self.state
                .actions
                .insert(list_action(&key, index), (key.clone(), index));
        }
        self.state.list_cache.insert(key.clone(), rows.clone());
        self.state.list_overrides.insert(key, rows);
        true
    }

    /// 清掉 `set_list_items` 的运行时覆盖；列表回到数据绑定 / 静态行。
    pub fn clear_list_overrides(&mut self) {
        self.state.list_overrides.clear();
    }

    /// 控件在 JSON `events` 里声明的处理器名；没声明返回 `None`。
    pub fn handler(&self, control: &str, action: &str) -> Option<String> {
        let qualified = self.qualified(control);
        let handlers = self
            .state
            .event_handlers
            .get(control)
            .or_else(|| self.state.event_handlers.get(&qualified))?;
        handlers.get(action).cloned()
    }

    /// 当前持有键盘焦点的自绘文本控件名。
    pub fn focused_text(&self) -> Option<&str> {
        self.state.focused_text.as_deref()
    }

    /// `scrollable_page` 当前垂直偏移；找不到时为 `None`。
    pub fn scroll_offset(&self, name: &str) -> Option<f32> {
        self.state
            .pages
            .get(name)
            .or_else(|| self.state.pages.get(&self.qualified(name)))
            .map(|page| page.offset.get())
    }

    /// 设置 `scrollable_page` 的垂直偏移；找不到时为 `false`。下一帧会按内容高度夹紧。
    pub fn set_scroll_offset(&mut self, name: &str, offset: f32) -> bool {
        let qualified = self.qualified(name);
        let key = if self.state.pages.contains_key(name) {
            name.to_owned()
        } else {
            qualified
        };
        let Some(page) = self.state.pages.get_mut(&key) else {
            return false;
        };
        page.offset.set(offset.max(0.0));
        true
    }

    /// 在当前偏移上加减一段；找不到时为 `false`。
    pub fn scroll_by(&mut self, name: &str, delta: f32) -> bool {
        let Some(offset) = self.scroll_offset(name) else {
            return false;
        };
        self.set_scroll_offset(name, offset + delta)
    }

    /// `combo_box` 当前选中项；控件还没建出来时为 `None`。
    pub fn combo_selected(&self, name: &str) -> Option<usize> {
        self.state
            .combos
            .get(&self.qualified(name))
            .and_then(ComboBox::selected)
    }

    /// `combo_box` 按钮当前显示的文字。
    pub fn combo_text(&self, name: &str) -> Option<String> {
        self.state
            .combos
            .get(&self.qualified(name))
            .map(|combo| combo.selected_text().to_owned())
    }

    /// `color_box` 当前颜色；控件还没建出来时为 `None`。
    pub fn color_box_color(&self, name: &str) -> Option<Rgba> {
        self.state
            .color_boxes
            .get(&self.qualified(name))
            .map(QuickColorBox::color)
    }

    /// `font_box` 当前字体选择；控件还没建出来时为 `None`。
    pub fn font_box_selection(&self, name: &str) -> Option<FontSelection> {
        self.state
            .font_boxes
            .get(&self.qualified(name))
            .map(QuickFontBox::selection)
    }

    /// 按名字取 `basket` 控件的只读状态；控件不存在时为 `None`。
    pub fn basket(&self, name: &str) -> Option<&Basket> {
        self.state
            .baskets
            .get(&self.qualified(name))
            .map(|entry| &entry.basket)
    }

    /// 按名字取 `basket` 控件的可变状态；控件不存在时为 `None`。
    pub fn basket_mut(&mut self, name: &str) -> Option<&mut Basket> {
        self.state
            .baskets
            .get_mut(&self.qualified(name))
            .map(|entry| &mut entry.basket)
    }

    /// `basket` 里的文件快照（按拖入顺序）；控件不存在时为 `None`。
    pub fn basket_files(&self, name: &str) -> Option<Vec<BasketFileInfo>> {
        self.basket(name).map(Basket::files)
    }

    /// `basket` 当前拿出的文件标识符；控件不存在或没拿出文件时为 `None`。
    pub fn basket_picked(&self, name: &str) -> Option<String> {
        self.basket(name)
            .and_then(|basket| basket.picked().map(str::to_owned))
    }

    /// 丢弃 `basket` 里指定的文件；`save_changes = true` 时先保存内存更改。
    pub fn basket_discard(
        &mut self,
        name: &str,
        id: &str,
        save_changes: bool,
    ) -> Result<(), BasketError> {
        self.basket_entry_mut(name)?.discard(id, save_changes)
    }

    /// 取消 `basket` 里指定文件的内存更改并重新加载。
    pub fn basket_reload(&mut self, name: &str, id: &str) -> Result<(), BasketError> {
        self.basket_entry_mut(name)?.reload(id)
    }

    /// 清除 `basket` 里所有文件；`save_changes = true` 时先保存。
    pub fn basket_clear(&mut self, name: &str, save_changes: bool) -> Result<(), BasketError> {
        self.basket_entry_mut(name)?.clear(save_changes)
    }

    /// 把 `basket` 里的文件复制到 `destination`（绝对路径）。
    pub fn basket_clone_to_file(
        &mut self,
        name: &str,
        id: &str,
        destination: &Path,
    ) -> Result<(), BasketError> {
        self.basket_entry_mut(name)?.clone_to_file(id, destination)
    }

    /// 拿出（选中）`basket` 里的文件，供 `basket_read_file` / `basket_save_file` 使用。
    pub fn basket_pick_up(&mut self, name: &str, id: &str) -> Result<(), BasketError> {
        self.basket_entry_mut(name)?.pick_up(id)
    }

    /// 读取 `basket` 当前拿出的文件。
    pub fn basket_read_file(
        &mut self,
        name: &str,
        mode: BasketIoMode,
    ) -> Result<BasketFileData, BasketError> {
        self.basket_entry_mut(name)?.read_file(mode)
    }

    /// 写 `basket` 当前拿出的文件（只改内存，等同步或保存后丢弃才落盘）。
    pub fn basket_save_file(
        &mut self,
        name: &str,
        mode: BasketIoMode,
        data: BasketFileData,
    ) -> Result<(), BasketError> {
        self.basket_entry_mut(name)?.save_file(mode, data)
    }

    /// 把 `basket` 里指定文件的内存更改同步到文件系统。
    pub fn basket_synchronize(&mut self, name: &str, id: &str) -> Result<(), BasketError> {
        self.basket_entry_mut(name)?.synchronize(id)
    }

    fn basket_entry_mut(&mut self, name: &str) -> Result<&mut Basket, BasketError> {
        let key = self.qualified(name);
        self.state
            .baskets
            .get_mut(&key)
            .map(|entry| &mut entry.basket)
            .ok_or(BasketError::UnknownBasket(key))
    }

    /// `calendar_box` 当前选中日期；控件还没建出来时为 `None`。
    pub fn calendar_selected(&self, name: &str) -> Option<CalendarDate> {
        self.state
            .calendars
            .get(&self.qualified(name))
            .and_then(CalendarBox::selected)
    }

    /// 设置 `list_box` 选中行；找不到控件时返回 `false`。
    pub fn set_list_selected(&mut self, name: &str, index: Option<usize>) -> bool {
        let Some(list) = self.state.lists.get_mut(&self.qualified(name)) else {
            return false;
        };
        list.selected = index.into_iter().collect();
        true
    }

    /// 设置 `list_box` 的完整选中集合；找不到控件时返回 `false`。
    /// 集合会排序并去重。
    pub fn set_list_selected_indices(&mut self, name: &str, indices: &[usize]) -> bool {
        let Some(list) = self.state.lists.get_mut(&self.qualified(name)) else {
            return false;
        };
        list.selected = indices.to_vec();
        list.selected.sort_unstable();
        list.selected.dedup();
        true
    }

    /// 设置 `combo_box` 选中项；控件还没建出来时返回 `false`。
    pub fn set_combo_selected(&mut self, name: &str, index: Option<usize>) -> bool {
        let Some(combo) = self.state.combos.get_mut(&self.qualified(name)) else {
            return false;
        };
        combo.set_selected(index);
        true
    }

    /// 设置 `calendar_box` 选中日期；控件还没建出来时返回 `false`。
    pub fn set_calendar_selected(&mut self, name: &str, date: Option<CalendarDate>) -> bool {
        let Some(calendar) = self.state.calendars.get_mut(&self.qualified(name)) else {
            return false;
        };
        calendar.set_selected(date);
        true
    }

    /// `calendar_box` 当前是否处于月份模式；控件还没建出来时为 `None`。
    pub fn calendar_month_mode(&self, name: &str) -> Option<bool> {
        self.state
            .calendars
            .get(&self.qualified(name))
            .map(CalendarBox::month_mode)
    }

    /// 设置 `calendar_box` 的月份模式；控件还没建出来时返回 `false`。
    pub fn set_calendar_month_mode(&mut self, name: &str, month_mode: bool) -> bool {
        let Some(calendar) = self.state.calendars.get_mut(&self.qualified(name)) else {
            return false;
        };
        calendar.set_month_mode(month_mode);
        true
    }

    /// 把 JSON 界面展开到这一帧的 [`View`]。
    ///
    /// `data` 是 `{{...}}` 数据绑定的来源；`maximized` 只影响根背景圆角与标题栏按钮。
    /// 这个入口用一个近似字宽测量模板行；需要精确测量时用 [`Self::build_with_measure`]。
    pub fn build(&mut self, view: &mut View, theme: &Theme, data: &Value, maximized: bool) {
        let mut measure = |text: &str, _slot: FontSlot, size: f32| {
            (text.chars().count() as f32 * size * 0.6, size * 1.25)
        };
        self.build_with_measure(view, theme, data, maximized, &mut measure);
    }

    /// 同 [`Self::build`]，但使用应用提供的文字测量；`list_box.subpage` 行模板按它排版。
    pub fn build_with_measure(
        &mut self,
        view: &mut View,
        theme: &Theme,
        data: &Value,
        maximized: bool,
        measure: &mut dyn FnMut(&str, FontSlot, f32) -> (f32, f32),
    ) {
        self.state.theme = Some(*theme);
        if let Err(errors) = self.validate_data(data) {
            for error in &errors {
                tracing::error!(%error, "布局绑定校验失败");
            }
            debug_assert!(
                errors.is_empty(),
                "布局绑定校验失败：{} 项，首项：{}",
                errors.len(),
                errors[0]
            );
        }
        let radius = if maximized {
            0.0
        } else {
            self.window.corner_radius
        };
        let host = view.size();
        self.host_size = host;
        let host_width = host.0;
        view.background_rounded(self.window.background.unwrap_or(theme.background), radius);
        let mut title_height = 0.0;
        if self.window.title_bar {
            let mut title_style = theme.title_bar();
            title_height = title_style.height;
            if let Some(color) = self.window.minimize_hover_back_color {
                title_style.minimize_hover_background = color;
            }
            if let Some(color) = self.window.minimize_hover_fore_color {
                title_style.minimize_hover_icon = color;
            }
            if let Some(color) = self.window.maximize_hover_back_color {
                title_style.maximize_hover_background = color;
            }
            if let Some(color) = self.window.maximize_hover_fore_color {
                title_style.maximize_hover_icon = color;
            }
            if let Some(color) = self.window.close_hover_back_color {
                title_style.close_hover_background = color;
            }
            if let Some(color) = self.window.close_hover_fore_color {
                title_style.close_hover_icon = color;
            }
            view.title_bar(
                &self.window.title,
                title_style,
                maximized,
                TitleBarButtons {
                    show_minimize: self.window.show_minimize,
                    show_maximize: self.window.show_maximize,
                    show_close: self.window.show_close,
                },
            );
        }
        let custom = self.custom.borrow();
        self.state.text_order.clear();
        self.state.focus_order.clear();
        self.state.buttons.clear();
        self.state.control_values.clear();
        for entry in self.state.tile_grids.values() {
            entry.geometry.borrow_mut().clear();
        }
        let page_id = build_node(
            view,
            theme,
            data,
            &self.page,
            &mut self.state,
            &custom,
            host_width,
            None,
            measure,
        );
        if let Some(page_id) = page_id
            && title_height > 0.0
        {
            // 根页面在标题栏下方：高度必须扣掉标题栏，否则会撑满整窗把底部挤出裁剪区。
            view.set_height(page_id, (host.1 - title_height).max(0.0));
        }

        drop(custom);
        self.prune_focus();
        if self.state.panels.is_empty() {
            return;
        }
        let custom = self.custom.borrow();
        let order = self.state.panel_order.clone();
        let panels = &mut self.state.panels;
        view.overlay_layer(|ui| {
            Self::build_panels(
                ui,
                theme,
                data,
                &custom,
                &order,
                panels,
                (0.0, 0.0),
                measure,
            );
        });
    }

    /// 按顺序构建面板；`origin` 是当前覆盖层的绝对文档坐标原点。
    #[allow(clippy::too_many_arguments)]
    fn build_panels(
        view: &mut View,
        theme: &Theme,
        data: &Value,
        custom: &HashMap<String, CustomBuilder>,
        order: &[String],
        panels: &mut HashMap<String, ActivePanelState>,
        origin: (f32, f32),
        measure: &mut dyn FnMut(&str, FontSlot, f32) -> (f32, f32),
    ) {
        let previous = view.set_overlay_origin(origin);
        for name in order {
            let Some(panel) = panels.get_mut(name) else {
                continue;
            };
            if !panel.visible {
                continue;
            }
            let title = if panel.title_template.trim().is_empty() {
                panel.fallback_title.clone()
            } else {
                resolve(&panel.title_template, data)
            };
            let style = ActivePanelStyle::from_theme(theme, title);
            let now = Instant::now();
            let rect = panel.visual_rect(now);
            let collapsed = panel.visual_collapsed(now);
            let scroll = panel.scroll.clone();
            let scroll_offset = scroll.offset.get();
            let content_ready = panel.content_ready;
            let opacity = panel.content_opacity(now);
            let layout = &mut panel.layout;
            view.active_panel(
                name.clone(),
                style,
                rect,
                collapsed,
                scroll,
                opacity,
                |content| {
                    if !content_ready {
                        return;
                    }
                    let child_origin = (
                        origin.0 + rect.x,
                        origin.1 + rect.y + HEADER_HEIGHT - scroll_offset,
                    );
                    layout.build_page(content, theme, data, custom, child_origin, measure);
                },
            );
        }
        view.set_overlay_origin(previous);
    }

    fn prune_focus(&mut self) {
        if self.state.focused_text.as_ref().is_some_and(|name| {
            !self.state.text_order.iter().any(|item| item == name)
                || self
                    .state
                    .text_edits
                    .get(name)
                    .is_some_and(|state| state.style.accessibility == TextAccessibility::Disabled)
        }) {
            self.state.focused_text = None;
        }
        if self.state.focused_control.as_ref().is_some_and(|name| {
            !self
                .state
                .focus_order
                .iter()
                .any(|entry| &entry.name == name)
        }) {
            self.state.focused_control = None;
        }
    }

    fn build_page(
        &mut self,
        view: &mut View,
        theme: &Theme,
        data: &Value,
        custom: &HashMap<String, CustomBuilder>,
        origin: (f32, f32),
        measure: &mut dyn FnMut(&str, FontSlot, f32) -> (f32, f32),
    ) {
        self.state.text_order.clear();
        self.state.focus_order.clear();
        self.state.buttons.clear();
        self.state.control_values.clear();
        for entry in self.state.tile_grids.values() {
            entry.geometry.borrow_mut().clear();
        }
        let _ = build_node(
            view,
            theme,
            data,
            &self.page,
            &mut self.state,
            custom,
            self.host_size.0,
            None,
            measure,
        );
        self.prune_focus();
        if self.state.panels.is_empty() {
            return;
        }
        let order = self.state.panel_order.clone();
        let panels = &mut self.state.panels;
        view.local_overlay_layer(|ui| {
            Self::build_panels(ui, theme, data, custom, &order, panels, origin, measure);
        });
    }
}

impl Drop for AppLayout {
    fn drop(&mut self) {
        for combo in self.state.combos.values_mut() {
            combo.set_enabled(false);
        }
        for calendar in self.state.calendars.values_mut() {
            calendar.set_enabled(false);
        }
        for hint in self.state.hints.values_mut() {
            hint.close();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn build_node(
    view: &mut View,
    theme: &Theme,
    data: &Value,
    node: &ParsedNode,
    state: &mut LayoutState,
    custom: &HashMap<String, CustomBuilder>,
    host_width: f32,
    default_min_width: Option<f32>,
    measure: &mut dyn FnMut(&str, FontSlot, f32) -> (f32, f32),
) -> Option<NodeId> {
    if !node.visible.resolve(data) {
        // 不可见节点整棵子树都不建：不占尺寸，也不产生 flex / grid 的间距。
        return None;
    }
    let id = match &node.node {
        Node::Stack { layout, children } => {
            let layout = layout.resolved(host_width);
            let style = StackStyle {
                gap: layout.gap,
                padding: layout.padding,
            };
            let child_min = if layout.kind == StackKind::Responsive {
                layout.min_item_width
            } else {
                None
            };
            let add = |ui: &mut View| {
                for child in children {
                    let _ = build_node(
                        ui, theme, data, child, state, custom, host_width, child_min, measure,
                    );
                }
            };
            match layout.kind {
                StackKind::Flex => view.flex(
                    match layout.direction {
                        Direction::Row => Axis::Row,
                        Direction::Column => Axis::Column,
                    },
                    layout.wrap,
                    layout.justify,
                    layout.align,
                    style,
                    add,
                ),
                StackKind::Responsive => {
                    view.flex(Axis::Row, true, layout.justify, layout.align, style, add)
                }
                StackKind::Grid => view.grid(
                    GridStyle {
                        // 只给了 `min_item_width`、没给 `columns`：按容器宽度自动算等宽列。
                        min_column_width: if layout.columns.is_empty() {
                            layout.min_item_width
                        } else {
                            None
                        },
                        columns: layout.columns,
                        rows: layout.rows,
                        gap: layout.gap,
                        row_gap: layout.row_gap,
                        column_gap: layout.column_gap,
                        padding: layout.padding,
                    },
                    add,
                ),
            }
        }
        Node::Panel {
            padding,
            background,
            radius,
            border_width,
            border_color,
            children,
        } => {
            let mut style = theme.panel();
            if let Some(padding) = padding {
                style.padding = Edges::all(*padding);
            }
            if let Some(background) = background {
                style.background = background.resolve(theme);
            }
            if let Some(radius) = radius {
                style.radius = *radius;
            }
            if let Some(border_width) = border_width {
                style.border_width = *border_width;
            }
            if let Some(border_color) = border_color {
                style.border_color = border_color.resolve(theme);
            }
            view.panel(style, |ui| {
                for child in children {
                    let _ = build_node(
                        ui, theme, data, child, state, custom, host_width, None, measure,
                    );
                }
            })
        }
        Node::Text { text, style } => {
            view.label(resolve(text, data), style.label_style(theme, data))
        }
        Node::TextBlock {
            text,
            style,
            auto_wrap,
            max_lines,
            ellipsis,
        } => view.text_block(
            resolve(text, data),
            style.text_block_style(theme, data, *auto_wrap, *max_lines, *ellipsis),
        ),
        Node::Image { src, name } => {
            let image = match name {
                Some(name) => state.images.get(name).cloned(),
                None => {
                    let path = resolve(src.as_deref().unwrap_or_default(), data);
                    state.image_by_path(&path)
                }
            };
            match image {
                Some(image) => view.image(image),
                None => {
                    tracing::warn!(?name, ?src, "image 节点没有可用位图");
                    view.spacer(0.0, 0.0)
                }
            }
        }
        Node::Button {
            name,
            text,
            enabled,
            font_size,
            background,
            hover_background,
            text_color,
            hover_text_color,
            selected,
            selected_background,
            selected_text_color,
        } => {
            let mut style = theme.button();
            style.enabled = enabled.resolve(data);
            if let Some(size) = font_size {
                style.size = *size;
            }
            if selected.resolve(data) {
                let background = selected_background
                    .as_ref()
                    .map_or(theme.accent, |color| color.resolve(theme));
                let color = selected_text_color
                    .as_ref()
                    .map_or(theme.accent_text, |color| color.resolve(theme));
                style.background = background;
                style.hover_background = background;
                style.color = color;
                style.hover_color = color;
            } else {
                if let Some(color) = background {
                    style.background = color.resolve(theme);
                }
                if let Some(color) = hover_background {
                    style.hover_background = color.resolve(theme);
                }
                if let Some(color) = text_color {
                    style.color = color.resolve(theme);
                }
                if let Some(color) = hover_text_color {
                    style.hover_color = color.resolve(theme);
                }
            }
            view.button(name, resolve(text, data), style)
        }
        Node::TextEdit {
            name,
            text,
            text_type,
            accessibility,
            integer_range,
            placeholder,
            family,
            ligature,
            max_length,
            keep_selection_on_blur,
            background,
            selection_background,
            selection_color,
            opacity,
            line_spacing,
        } => {
            let mut style = TextEditStyle {
                text_type: *text_type,
                ..theme.text_edit()
            };
            style.accessibility = accessibility.resolve(data);
            style.integer_range = *integer_range;
            style.placeholder = placeholder.clone();
            style.family = family.clone();
            style.ligature = *ligature;
            style.max_length = *max_length;
            style.keep_selection_on_blur = *keep_selection_on_blur;
            if let Some(background) = background {
                style.fill = Some(background.resolve(theme));
            }
            if let Some(color) = selection_background {
                style.selection_background = Some(*color);
            }
            if let Some(color) = selection_color {
                style.selection_color = Some(*color);
            }
            style.opacity = *opacity;
            style.line_spacing = *line_spacing;
            {
                let text = resolve(text, data);
                let (editor, geometry) =
                    state.text_editor(name, &text, &style, false, TabKeyFunction::Focus);
                let focused = state.focused_text.as_deref() == Some(name.as_str());
                let caret_visible = state.caret_visible(name);
                view.self_drawn_text_edit(
                    name.clone(),
                    editor,
                    geometry,
                    style,
                    focused,
                    caret_visible,
                    false,
                )
            }
        }
        Node::TextBox {
            name,
            text,
            auto_wrap,
            accessibility,
            placeholder,
            family,
            ligature,
            max_length,
            keep_selection_on_blur,
            selection_background,
            selection_color,
            opacity,
            line_spacing,
            tab_key_function,
        } => {
            let mut style = theme.text_box(80.0);
            if let Some(auto_wrap) = auto_wrap {
                style.auto_line_wrap = auto_wrap.resolve(data);
            }
            style.accessibility = accessibility.resolve(data);
            style.placeholder = placeholder.clone();
            style.family = family.clone();
            style.ligature = *ligature;
            style.max_length = *max_length;
            style.keep_selection_on_blur = *keep_selection_on_blur;
            if let Some(color) = selection_background {
                style.selection_background = Some(*color);
            }
            if let Some(color) = selection_color {
                style.selection_color = Some(*color);
            }
            style.opacity = *opacity;
            style.line_spacing = *line_spacing;
            {
                let text = resolve(text, data);
                let (editor, geometry) =
                    state.text_editor(name, &text, &style, true, *tab_key_function);
                let focused = state.focused_text.as_deref() == Some(name.as_str());
                let caret_visible = state.caret_visible(name);
                view.self_drawn_text_edit(
                    name.clone(),
                    editor,
                    geometry,
                    style,
                    focused,
                    caret_visible,
                    true,
                )
            }
        }
        Node::RadioButton {
            name,
            group,
            index,
            value,
            enabled,
        } => {
            let mut style = theme.radio_button();
            style.group = group.clone();
            style.index = *index;
            style.value = value.resolve(data);
            style.enabled = enabled.resolve(data);
            view.radio_button(name, style)
        }
        Node::CheckBox {
            name,
            value,
            enabled,
        } => {
            let mut style = theme.check_box();
            style.value = value.resolve(data);
            style.enabled = enabled.resolve(data);
            view.check_box(name, style)
        }
        Node::Switch {
            name,
            value,
            enabled,
        } => {
            let mut style = theme.switch();
            style.value = value.resolve(data);
            style.enabled = enabled.resolve(data);
            view.switch(name, style)
        }
        Node::CheckBoxWithLabel {
            name,
            value,
            enabled,
            label,
            gap,
        } => {
            let mut style = theme.check_box();
            style.value = value.resolve(data);
            style.enabled = enabled.resolve(data);
            view.check_box_with_label(
                name,
                style,
                resolve(&label.text, data),
                label.style.label_style(theme, data),
                *gap,
            )
        }
        Node::RadioButtonWithLabel {
            name,
            group,
            index,
            value,
            enabled,
            label,
            gap,
        } => {
            let mut style = theme.radio_button();
            style.group = group.clone();
            style.index = *index;
            style.value = value.resolve(data);
            style.enabled = enabled.resolve(data);
            view.radio_button_with_label(
                name,
                style,
                resolve(&label.text, data),
                label.style.label_style(theme, data),
                *gap,
            )
        }
        Node::SwitchWithLabel {
            name,
            value,
            enabled,
            label,
            gap,
        } => {
            let mut style = theme.switch();
            style.value = value.resolve(data);
            style.enabled = enabled.resolve(data);
            view.switch_with_label(
                name,
                style,
                resolve(&label.text, data),
                label.style.label_style(theme, data),
                *gap,
            )
        }
        Node::NumericSlideRail {
            name,
            width,
            minimum,
            maximum,
            value,
            enabled,
        } => {
            let mut style = theme.numeric_slide_rail();
            style.width = *width;
            style.minimum = *minimum;
            style.maximum = maximum.resolve(data).unwrap_or(100.0).round() as i64;
            style.value = value.resolve(data).unwrap_or(*minimum as f32).round() as i64;
            style.enabled = enabled.resolve(data);
            view.numeric_slide_rail(name, style)
        }
        Node::LoadingBar { style, value } => {
            let value = value.resolve(data).unwrap_or(0.0);
            let value = if value.is_finite() {
                value.round().clamp(0.0, 100.0) as u8
            } else {
                0
            };
            view.loading_bar(style.resolve(data), value)
        }
        Node::ButtonSlideRail {
            name,
            list,
            selected,
            border_color,
            back_color,
            slider_color,
            selected_item_color,
            normal_item_color,
            text_size,
            padding,
            gap,
            radius,
            thumb_inset,
            enabled,
        } => {
            let selected = state
                .rails
                .get(name)
                .map_or(*selected, |rail| rail.selected)
                .min(list.len().saturating_sub(1));
            let mut style = theme.button_slide_rail();
            if let Some(size) = text_size
                .as_ref()
                .and_then(|size| size.resolve(data))
                .filter(|size| *size > 0.0)
            {
                style.text_size = size;
            }
            if let Some(value) = padding {
                style.padding = *value;
            }
            if let Some(value) = gap {
                style.gap = *value;
            }
            if let Some(value) = radius {
                style.radius = *value;
            }
            if let Some(value) = thumb_inset {
                style.thumb_inset = *value;
            }
            style.enabled = enabled.resolve(data);
            style.list = list.clone();
            style.selected = selected;
            if let Some(color) = border_color {
                style.border_color = *color;
            }
            if let Some(color) = back_color {
                style.back_color = *color;
            }
            style.slider_color = slider_color.unwrap_or(style.border_color);
            if let Some(color) = selected_item_color {
                style.selected_item_color = *color;
            }
            if let Some(color) = normal_item_color {
                style.normal_item_color = *color;
            }
            view.button_slide_rail(name, style)
        }
        Node::TileGrid {
            name,
            items,
            grid_width,
            grid_height,
            tile_size,
            padding,
            text_size,
            hover_background,
            hover_border,
            hover_text,
        } => {
            let mut style = theme.tile_grid();
            if let Some(width) = grid_width.resolve(data).filter(|value| *value > 0.0) {
                style.grid_width = width;
            }
            if let Some(height) = grid_height.resolve(data).filter(|value| *value > 0.0) {
                style.grid_height = height;
            }
            if let Some(size) = tile_size.resolve(data).filter(|value| *value > 0.0) {
                style.tile_size = size;
            }
            style.padding = padding
                .as_ref()
                .and_then(|padding| padding.resolve(data))
                .unwrap_or(0.0)
                .max(0.0);
            style.text_size = text_size
                .as_ref()
                .and_then(|size| size.resolve(data))
                .filter(|size| *size > 0.0);
            if let Some(color) = hover_background {
                style.hover_background = color.resolve(theme);
            }
            if let Some(color) = hover_border {
                style.hover_border = color.resolve(theme);
            }
            if let Some(color) = hover_text {
                style.hover_text = color.resolve(theme);
            }
            let resolved_items = tile_items_from_data(items, data);
            let geometry = state
                .tile_grids
                .entry(name.clone())
                .or_default()
                .geometry
                .clone();
            view.tile_grid(name, style, resolved_items, geometry)
        }
        Node::HintBox {
            name,
            hint_text,
            text_color,
            text_font,
            shape_color,
        } => {
            let text = resolve(hint_text, data);
            let hint = state
                .hints
                .entry(name.clone())
                .or_insert_with(|| crate::hint_box::HintBox::new(name.clone(), text.clone()));
            hint.set_text(text);
            hint.set_text_style(*text_color, text_font.clone());
            let shape_color = shape_color.unwrap_or(Color::rgb(0x33, 0x33, 0x33));
            crate::hint_box::build_icon(view, name, shape_color)
        }
        Node::DropDownButton {
            name,
            text,
            width,
            editable,
            enabled,
            expanded,
        } => {
            let mut style = theme.drop_down_button();
            style.text = resolve(text, data);
            style.width = *width;
            style.editable = *editable;
            style.enabled = enabled.resolve(data);
            style.expanded = expanded.resolve(data);
            if style.editable {
                let edit_name = format!("{name}/edit");
                let focused = state.focused_text.as_deref() == Some(edit_name.as_str());
                let caret_visible = state.caret_visible(&edit_name);
                let edit_style = TextEditStyle {
                    height: style.height,
                    radius: 0.0,
                    fill: None,
                    border: None,
                    border_width: 0.0,
                    text_color: Some(style.text_color),
                    caret_color: Some(style.text_color),
                    size: style.size,
                    ..TextEditStyle::default()
                };
                let (editor, geometry) = state.text_editor(
                    &edit_name,
                    &style.text,
                    &edit_style,
                    false,
                    TabKeyFunction::Focus,
                );
                view.drop_down_button_edit(
                    name.clone(),
                    style,
                    Some(editor),
                    Some(geometry),
                    focused,
                    caret_visible,
                )
            } else {
                view.drop_down_button(name, style)
            }
        }
        Node::FlexSpacer => view.flex_spacer(),
        Node::Custom { name } => {
            if let Some(builder) = custom.get(name) {
                builder(view, theme, data, name)
            } else {
                tracing::warn!(name, "custom 节点没有注册 Rust 构建器，跳过");
                view.spacer(0.0, 0.0)
            }
        }
        Node::ListBox {
            name,
            height,
            max_visible_items,
            items,
            multiple,
            row_template,
            ..
        } => {
            let mut style = theme.list_box(*height);
            style.max_visible_items = *max_visible_items;
            let list_state = state.lists.entry(name.clone()).or_default().clone();
            let resolved_items = state
                .list_overrides
                .get(name)
                .cloned()
                .unwrap_or_else(|| list_items_from_data(items, data));
            state
                .list_cache
                .insert(name.clone(), resolved_items.clone());
            let checkbox_slot = if *multiple {
                style.checkbox_left.max(0.0)
                    + style.checkbox_size.max(1.0)
                    + style.checkbox_gap.max(0.0)
            } else {
                0.0
            };
            if let Some(template) = row_template {
                let inset = (style.border_width.max(0.0) + style.content_gap.max(0.0)) * 2.0;
                let row_width = (host_width - inset - 12.0 - checkbox_slot).max(1.0);
                let mut rows = Vec::with_capacity(resolved_items.len());
                for (index, item) in resolved_items.iter().enumerate() {
                    let row_data = list_row_data(data, name, item, index);
                    let mut row_view = View::new(row_width, 4096.0);
                    row_view.set_dpi((view.scale() * 96.0).round() as u32);
                    let mut row_state = LayoutState::default();
                    let template_id = build_node(
                        &mut row_view,
                        theme,
                        &row_data,
                        template,
                        &mut row_state,
                        custom,
                        row_width,
                        None,
                        measure,
                    );
                    let document = row_view.build(|text, slot, size| measure(text, slot, size));
                    let row_height = match template_id {
                        None => 0.0,
                        Some(id) => row_view
                            .node_rect(id)
                            .map_or(32.0, |rect| rect.height.max(1.0)),
                    };
                    let action = item
                        .action
                        .clone()
                        .unwrap_or_else(|| list_action(name, index));
                    state.actions.insert(action.clone(), (name.clone(), index));
                    rows.push(PrebuiltRow {
                        elements: document.elements,
                        height: row_height,
                        action: Some(action),
                    });
                }
                view.list_box_rows(name.clone(), style, list_state, rows)
            } else {
                let items: Vec<ListItem> = resolved_items
                    .iter()
                    .enumerate()
                    .map(|(index, item)| {
                        let action = item
                            .action
                            .clone()
                            .unwrap_or_else(|| list_action(name, index));
                        state.actions.insert(action.clone(), (name.clone(), index));
                        let mut built = ListItem::new(resolve(&item.title, data)).action(action);
                        if let Some(detail) = &item.detail {
                            built = built.detail(resolve(detail, data));
                        }
                        built
                    })
                    .collect();
                view.list_box(name, &items, style, list_state)
            }
        }
        Node::ScrollablePage {
            name,
            padding,
            gap,
            client_gap,
            scrollbar,
            subpage: _,
            children,
        } => {
            let height = match node.attrs.height.as_ref().and_then(|h| h.resolve(data)) {
                Some(ResolvedDimension::Points(points)) => points.max(1.0),
                _ => 200.0,
            };
            let mut style = theme.scrollable_page(height);
            if let Some(padding) = padding {
                style.padding = Edges::all(*padding);
            }
            if let Some(gap) = gap {
                style.gap = *gap;
            }
            if let Some(client_gap) = client_gap {
                style.client_gap = *client_gap;
            }
            if let Some(scrollbar) = scrollbar {
                style.scrollbar = *scrollbar;
            }
            let page_state = state.pages.entry(name.clone()).or_default().clone();
            view.scrollable_page(name, style, page_state, |ui| {
                for child in children {
                    let _ = build_node(
                        ui, theme, data, child, state, custom, host_width, None, measure,
                    );
                }
            })
        }
        Node::ComboBox {
            name,
            items,
            selected,
            placeholder,
            width,
            editable,
            enabled,
            max_list_height,
            max_visible_items,
        } => {
            let resolved_items = combo_items_from_data(items, data);
            let resolved: Vec<String> = resolved_items
                .iter()
                .map(|item| resolve(item, data))
                .collect();
            let edit_name = format!("{name}/edit");
            let focused = state.focused_text.as_deref() == Some(edit_name.as_str());
            let caret_visible = state.caret_visible(&edit_name);
            let combo = state.combos.entry(name.clone()).or_insert_with(|| {
                let mut list = theme.text_list();
                list.max_visible_items = *max_visible_items;
                let mut style = ComboBoxStyle {
                    button: theme.drop_down_button(),
                    list,
                    theme: *theme,
                    max_list_height: *max_list_height,
                    ..ComboBoxStyle::default()
                };
                style.button.width = *width;
                style.button.editable = *editable;
                let mut combo = ComboBox::new(name.clone(), resolved.clone(), style);
                combo.set_placeholder(placeholder.clone());
                combo.set_selected(*selected);
                combo
            });
            let style = combo.style_mut();
            style.button = theme.drop_down_button();
            style.button.width = *width;
            style.button.editable = *editable;
            style.list = theme.text_list();
            style.list.max_visible_items = *max_visible_items;
            style.theme = *theme;
            style.max_list_height = *max_list_height;
            let enabled = enabled.resolve(data);
            if combo.is_enabled() != enabled {
                combo.set_enabled(enabled);
            }
            if combo.items() != resolved.as_slice() {
                combo.set_items(resolved);
            }
            combo.set_display_state(focused, caret_visible);
            let id = combo.view(view);
            if let Some((editor, geometry, style)) = combo.edit_state() {
                state.register_text_editor(&edit_name, editor, geometry, &style);
            }
            id
        }
        Node::CalendarBox {
            name,
            selected,
            width,
            placeholder,
            month_mode,
            enabled,
        } => {
            let calendar = state.calendars.entry(name.clone()).or_insert_with(|| {
                let mut style = CalendarStyle::from_theme(*theme);
                style.button.width = *width;
                let mut calendar = CalendarBox::new(name.clone(), style);
                calendar.set_placeholder(placeholder.clone());
                calendar.set_selected(*selected);
                calendar.set_month_mode(*month_mode);
                calendar
            });
            let style = calendar.style_mut();
            *style = CalendarStyle::from_theme(*theme);
            style.button.width = *width;
            let enabled = enabled.resolve(data);
            if calendar.is_enabled() != enabled {
                calendar.set_enabled(enabled);
            }
            calendar.view(view)
        }
        Node::ColorBox {
            name,
            color,
            use_opacity,
        } => {
            let use_opacity = use_opacity.resolve(data);
            let resolved = color.as_ref().and_then(|spec| spec.resolve(data));
            let changed = resolved
                .is_some_and(|color| state.last_color_specs.get(name).copied() != Some(color));
            let widget = state
                .color_boxes
                .entry(name.clone())
                .or_insert_with(|| QuickColorBox::new(name.clone()));
            if widget.use_opacity() != use_opacity {
                widget.set_use_opacity(use_opacity);
            }
            if changed {
                let color = resolved.expect("changed 只会在 resolved 为 Some 时成立");
                widget.set_color(color);
                state.last_color_specs.insert(name.clone(), color);
            }
            widget.view(view, theme, name)
        }
        Node::FontBox {
            name,
            family,
            size,
            bold,
            light,
            italic,
            underline,
            strike,
        } => {
            let resolved = ResolvedFontSpec {
                family: family.as_ref().map(|family| resolve(family, data)),
                size: size
                    .as_ref()
                    .and_then(|size| size.resolve(data))
                    .map(|size| size.round().max(7.0) as u32),
                bold: bold.as_ref().map(|value| value.resolve(data)),
                light: light.as_ref().map(|value| value.resolve(data)),
                italic: italic.as_ref().map(|value| value.resolve(data)),
                underline: underline.as_ref().map(|value| value.resolve(data)),
                strike: strike.as_ref().map(|value| value.resolve(data)),
            };
            let changed = state.last_font_specs.get(name) != Some(&resolved);
            let widget = state
                .font_boxes
                .entry(name.clone())
                .or_insert_with(|| QuickFontBox::new(name.clone()));
            if changed {
                let mut selection = widget.selection();
                resolved.apply(&mut selection);
                widget.set_selection(selection);
                state.last_font_specs.insert(name.clone(), resolved);
            }
            widget.view(view, theme, name)
        }
        Node::Basket {
            name,
            border_color,
            border_width,
            border_dash,
            fill_color,
            text,
            text_color,
            text_font,
            ..
        } => {
            let (geometry, enabled) = match state.baskets.get(name) {
                Some(entry) => (entry.rect.clone(), !entry.basket.is_disabled()),
                None => (Rc::new(Cell::new(Rect::default())), false),
            };
            let mut style = BasketStyle::from_theme(theme);
            if let Some(color) = border_color {
                style.border_color = color.resolve(theme);
            }
            if let Some(width) = border_width {
                style.border_width = *width;
            }
            style.border_dash = *border_dash;
            if let Some(color) = fill_color {
                style.fill_color = color.resolve(theme);
            }
            style.text = resolve(text, data);
            if let Some(color) = text_color {
                style.text_color = color.resolve(theme);
            }
            if let Some(font) = text_font {
                style.text_font = font.clone();
            }
            style.enabled = enabled;
            view.basket(style, geometry)
        }
        Node::Table(spec) => {
            let header = table_cells_from_data(&spec.header, data);
            let rows = table_rows_for_build(spec, data);
            let mut style = TableStyle::new(spec.columns.clone());
            style.cell_justify = spec.cell_justify;
            if let Some(row_gap) = spec.row_gap {
                style.row_gap = row_gap;
            }
            if let Some(padding) = spec.padding {
                style.padding = Edges::all(padding);
            }
            if let Some(cell_padding) = spec.cell_padding {
                style.cell_padding = Edges::all(cell_padding);
            }
            style.header_background = spec.header_background.then_some(theme.surface_alt);
            style.separator_color = theme.border;
            if !spec.separator {
                style.separator_thickness = 0.0;
            }
            let table = view.table(style, |table| {
                if !header.is_empty() {
                    table.header(|row| {
                        for cell in &header {
                            add_table_cell(
                                row, cell, theme, data, true, state, custom, host_width, measure,
                            );
                        }
                    });
                }
                for (index, row_data) in rows.iter().enumerate() {
                    table.row(|row| {
                        let cell_data = row_data.data.as_ref().unwrap_or(data);
                        for cell in &row_data.cells {
                            add_table_cell(
                                row, cell, theme, cell_data, false, state, custom, host_width,
                                measure,
                            );
                        }
                    });
                    if spec.separator && index + 1 < rows.len() {
                        table.separator();
                    }
                }
            });
            if spec.full_width {
                view.set_width_percent(table, 1.0);
            }
            table
        }
        Node::Spacer => view.spacer(0.0, 0.0),
        Node::ActivePanel(_) => {
            // 由 AppLayout::build 的顶层覆盖层统一构建，不进入普通流。
            view.spacer(0.0, 0.0)
        }
    };
    node.attrs.apply(view, id, data, default_min_width);
    state.record_control_value(&node.node, data);
    state.record_focus(&node.node, data);
    Some(id)
}

#[allow(clippy::too_many_arguments)]
fn add_table_cell(
    row: &mut crate::view::TableRow<'_>,
    cell: &TableCellSpec,
    theme: &Theme,
    data: &Value,
    header: bool,
    state: &mut LayoutState,
    custom: &HashMap<String, CustomBuilder>,
    host_width: f32,
    measure: &mut dyn FnMut(&str, FontSlot, f32) -> (f32, f32),
) {
    match &cell.content {
        TableCellContent::Text { text, style } => {
            let style = match (style, header) {
                (Some(style), _) => label_style(theme, *style),
                (None, true) => theme.muted(),
                (None, false) => theme.label(),
            };
            let text = resolve(text, data);
            if cell.span > 1 {
                row.cell_span(cell.span, |ui| {
                    ui.label(text, style);
                });
            } else {
                row.label(text, style);
            }
        }
        TableCellContent::Nodes(nodes) => {
            let add = |ui: &mut View| {
                for node in nodes {
                    let _ = build_node(
                        ui, theme, data, node, state, custom, host_width, None, measure,
                    );
                }
            };
            if cell.span > 1 {
                row.cell_span(cell.span, add);
            } else {
                row.cell(add);
            }
        }
    }
}

fn label_style(theme: &Theme, style: TextStyle) -> LabelStyle {
    match style {
        TextStyle::Normal => theme.label(),
        TextStyle::Muted => theme.muted(),
        TextStyle::Title => theme.title(),
    }
}

fn tile_items_from_data(source: &BindingList<TileItem>, data: &Value) -> Vec<TileItem> {
    match source {
        BindingList::Static(items) => items.clone(),
        BindingList::Binding(path) => lookup_value(data, path)
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .enumerate()
                    .filter_map(|(index, item)| {
                        parse_tile_item(item, &format!("tile_grid.items[{index}]")).ok()
                    })
                    .collect()
            })
            .unwrap_or_default(),
    }
}

fn list_items_from_data(source: &BindingList<ListItemSpec>, data: &Value) -> Vec<ListItemSpec> {
    match source {
        BindingList::Static(items) => items.clone(),
        BindingList::Binding(path) => lookup_value(data, path)
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .enumerate()
                    .filter_map(|(index, item)| {
                        parse_list_item(item, &format!("list_box.items[{index}]")).ok()
                    })
                    .collect()
            })
            .unwrap_or_default(),
    }
}

fn combo_items_from_data(source: &BindingList<String>, data: &Value) -> Vec<String> {
    match source {
        BindingList::Static(items) => items.clone(),
        BindingList::Binding(path) => lookup_value(data, path)
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default(),
    }
}

fn table_cells_from_data(source: &BindingList<TableCellSpec>, data: &Value) -> Vec<TableCellSpec> {
    match source {
        BindingList::Static(cells) => cells.clone(),
        BindingList::Binding(path) => lookup_value(data, path)
            .and_then(Value::as_array)
            .map(|cells| {
                cells
                    .iter()
                    .enumerate()
                    .filter_map(|(index, cell)| {
                        parse_table_cell(cell, &format!("table.header[{index}]")).ok()
                    })
                    .collect()
            })
            .unwrap_or_default(),
    }
}

fn table_rows_from_data(
    source: &BindingList<Vec<TableCellSpec>>,
    data: &Value,
) -> Vec<Vec<TableCellSpec>> {
    match source {
        BindingList::Static(rows) => rows.clone(),
        BindingList::Binding(path) => lookup_value(data, path)
            .and_then(Value::as_array)
            .map(|rows| {
                rows.iter()
                    .enumerate()
                    .filter_map(|(index, row)| {
                        parse_table_cells(row, &format!("table.rows[{index}]")).ok()
                    })
                    .collect()
            })
            .unwrap_or_default(),
    }
}

/// 一行表格内容；`data` 为 `Some` 时表示这一行的 `{{...}}` 按行对象解析。
struct TableRowData {
    cells: Vec<TableCellSpec>,
    data: Option<Value>,
}

fn table_rows_for_build(spec: &TableSpec, data: &Value) -> Vec<TableRowData> {
    if let (Some(template), Some(values)) = (&spec.row_template, &spec.row_values) {
        let rows: Vec<Value> = match values {
            BindingList::Static(rows) => rows.clone(),
            BindingList::Binding(path) => lookup_value(data, path)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
        };
        return rows
            .into_iter()
            .enumerate()
            .map(|(index, row)| {
                let mut cells = template.clone();
                for (column, cell) in cells.iter_mut().enumerate() {
                    prefix_table_cell(cell, &format!("table.rows[{index}][{column}]/"));
                }
                TableRowData {
                    cells,
                    data: Some(row),
                }
            })
            .collect();
    }
    table_rows_from_data(&spec.rows, data)
        .into_iter()
        .map(|cells| TableRowData { cells, data: None })
        .collect()
}

fn list_action(name: &str, index: usize) -> String {
    format!("{name}#{index}")
}

/// 处理一次列表行点击：单选替换，复选切换。
fn apply_list_click(
    list: &mut ListBoxState,
    name: &str,
    index: usize,
    events: &mut Vec<LayoutEvent>,
) {
    if list.multiple {
        if let Some(position) = list.selected.iter().position(|selected| *selected == index) {
            list.selected.remove(position);
        } else {
            list.selected.push(index);
            list.selected.sort_unstable();
        }
        events.push(LayoutEvent::ListSelectionChanged {
            name: name.to_owned(),
            selected: list.selected.clone(),
        });
    } else if list.selected.first().copied() != Some(index) {
        list.selected = vec![index];
        events.push(LayoutEvent::ListSelected {
            name: name.to_owned(),
            index,
        });
    }
}

/// 行模板的每行数据：全局 data + 该行的 title / detail / action / index。
fn list_row_data(data: &Value, name: &str, item: &ListItemSpec, index: usize) -> Value {
    let mut object = match data {
        Value::Object(object) => object.clone(),
        _ => serde_json::Map::new(),
    };
    object.insert(
        "title".to_owned(),
        Value::String(resolve(&item.title, data)),
    );
    object.insert(
        "detail".to_owned(),
        Value::String(
            item.detail
                .as_deref()
                .map_or_else(String::new, |detail| resolve(detail, data)),
        ),
    );
    object.insert(
        "action".to_owned(),
        Value::String(
            item.action
                .clone()
                .unwrap_or_else(|| list_action(name, index)),
        ),
    );
    object.insert("index".to_owned(), Value::from(index));
    Value::Object(object)
}

/// 从 `{name}.button_slide_rail.{index}` 解析按钮滑轨点击；同名前缀取最长的控件名。
fn tile_grid_action(
    action: &str,
    grids: &HashMap<String, TileGridEntry>,
) -> Option<(String, usize)> {
    grids
        .keys()
        .filter_map(|name| {
            let prefix = format!("{name}.tile_grid.");
            let index = action.strip_prefix(&prefix)?.parse::<usize>().ok()?;
            Some((name.clone(), index))
        })
        .max_by_key(|(name, _)| name.len())
}

fn rail_action(
    action: &str,
    rails: &HashMap<String, ButtonSlideRailState>,
) -> Option<(String, usize)> {
    rails
        .keys()
        .filter_map(|name| {
            let prefix = format!("{name}.button_slide_rail.");
            let index = action.strip_prefix(&prefix)?.parse::<usize>().ok()?;
            Some((name.clone(), index))
        })
        .max_by_key(|(name, _)| name.len())
}

fn contains(rect: Rect, x: f32, y: f32) -> bool {
    x >= rect.x && x < rect.x + rect.width && y >= rect.y && y < rect.y + rect.height
}

fn collapse_button_rect(rect: Rect) -> Rect {
    let size = COLLAPSE_BUTTON;
    Rect::new(
        (rect.x + rect.width - 8.0 - size).max(rect.x),
        rect.y + (HEADER_HEIGHT - size).max(0.0) * 0.5,
        size.min(rect.width),
        size.min(HEADER_HEIGHT),
    )
}

/// 把指针事件平移 `(dx, dy)`；其他事件不需要转换，返回 `None`。
fn translate_event(event: &AppEvent, dx: f32, dy: f32) -> Option<AppEvent> {
    match event {
        AppEvent::MouseMoved { x, y } => Some(AppEvent::MouseMoved {
            x: x + dx,
            y: y + dy,
        }),
        AppEvent::MouseButton {
            button,
            pressed,
            x,
            y,
        } => Some(AppEvent::MouseButton {
            button: *button,
            pressed: *pressed,
            x: x + dx,
            y: y + dy,
        }),
        AppEvent::FilesDropped { x, y, paths } => Some(AppEvent::FilesDropped {
            x: x + dx,
            y: y + dy,
            paths: paths.clone(),
        }),
        _ => None,
    }
}

fn edge_cursor(edges: ResizeEdges) -> CursorKind {
    match (edges.left || edges.right, edges.top || edges.bottom) {
        (true, true) => {
            let nwse = (edges.left && edges.top) || (edges.right && edges.bottom);
            if nwse {
                CursorKind::SizeNwse
            } else {
                CursorKind::SizeNesw
            }
        }
        (true, false) => CursorKind::SizeEw,
        (false, true) => CursorKind::SizeNs,
        (false, false) => CursorKind::Arrow,
    }
}

fn resize_edges(rect: Rect, x: f32, y: f32) -> ResizeEdges {
    let left = x - rect.x <= RESIZE_BORDER;
    let right = rect.x + rect.width - x <= RESIZE_BORDER;
    let top = y - rect.y <= RESIZE_BORDER;
    let bottom = rect.y + rect.height - y <= RESIZE_BORDER;
    let corner_left = x - rect.x <= RESIZE_CORNER;
    let corner_right = rect.x + rect.width - x <= RESIZE_CORNER;
    let corner_top = y - rect.y <= RESIZE_CORNER;
    let corner_bottom = rect.y + rect.height - y <= RESIZE_CORNER;
    if (corner_left || corner_right) && (corner_top || corner_bottom) {
        ResizeEdges {
            left: corner_left,
            right: corner_right,
            top: corner_top,
            bottom: corner_bottom,
        }
    } else {
        ResizeEdges {
            left,
            right,
            top,
            bottom,
        }
    }
}

/// 拖动时吸附到窗口四边与附近面板的四条边；距离 `SNAP_DISTANCE` 以内贴齐。
fn snap_position(rect: Rect, host: (f32, f32), others: &[Rect]) -> Rect {
    let mut xs = Vec::new();
    let mut ys = Vec::new();
    if host.0 > 0.0 {
        xs.push(0.0);
        xs.push((host.0 - rect.width).max(0.0));
    }
    if host.1 > 0.0 {
        ys.push(0.0);
        ys.push((host.1 - rect.height).max(0.0));
    }
    // 只有另一个面板在垂直方向接近时才用它的左右边做横向吸附，
    // 水平方向接近时才用它的上下边做纵向吸附；否则隔得很远也会莫名贴过去。
    let reach = SNAP_DISTANCE * 2.0;
    for other in others {
        let near_x = rect.x < other.right() + reach && rect.right() > other.x - reach;
        let near_y = rect.y < other.bottom() + reach && rect.bottom() > other.y - reach;
        if near_y {
            xs.push(other.x);
            xs.push(other.right());
            xs.push(other.x - rect.width);
            xs.push(other.right() - rect.width);
        }
        if near_x {
            ys.push(other.y);
            ys.push(other.bottom());
            ys.push(other.y - rect.height);
            ys.push(other.bottom() - rect.height);
        }
    }
    Rect::new(
        snap_axis(rect.x, &xs),
        snap_axis(rect.y, &ys),
        rect.width,
        rect.height,
    )
}

fn snap_axis(value: f32, candidates: &[f32]) -> f32 {
    let mut best = value;
    let mut best_delta = SNAP_DISTANCE;
    for &candidate in candidates {
        let delta = (candidate - value).abs();
        if delta <= best_delta {
            best = candidate;
            best_delta = delta;
        }
    }
    best
}

/// 拖动结束靠近窗口边缘时停靠：顶部铺满内容区，左右各占半屏。
fn dock_rect(host: (f32, f32), point: (f32, f32)) -> Option<Rect> {
    if host.0 <= 0.0 || host.1 <= 0.0 {
        return None;
    }
    if point.1 <= SNAP_DISTANCE {
        return Some(Rect::new(0.0, 0.0, host.0, host.1));
    }
    let half = (host.0 * 0.5).max(1.0);
    if point.0 <= SNAP_DISTANCE {
        return Some(Rect::new(0.0, 0.0, half, host.1));
    }
    if point.0 >= host.0 - SNAP_DISTANCE {
        return Some(Rect::new(host.0 - half, 0.0, half, host.1));
    }
    None
}

fn clamp_position(rect: Rect, host: (f32, f32)) -> Rect {
    let x = if host.0 > 0.0 {
        rect.x.clamp(0.0, (host.0 - rect.width).max(0.0))
    } else {
        rect.x
    };
    let y = if host.1 > 0.0 {
        rect.y.clamp(0.0, (host.1 - rect.height).max(0.0))
    } else {
        rect.y
    };
    Rect::new(x, y, rect.width, rect.height)
}

fn clamp_panel_rect(rect: Rect, limits: PanelLimits) -> Rect {
    let host = limits.host;
    let limit_w = if host.0 > 0.0 { host.0 } else { f32::INFINITY };
    let limit_h = if host.1 > 0.0 { host.1 } else { f32::INFINITY };
    let max_w = limits
        .max_width
        .unwrap_or(f32::INFINITY)
        .min(limit_w)
        .max(1.0);
    let max_h = limits
        .max_height
        .unwrap_or(f32::INFINITY)
        .min(limit_h)
        .max(1.0);
    let min_w = limits.min_width.min(max_w).max(1.0);
    let min_h = limits.min_height.min(max_h).max(1.0);
    let width = rect.width.clamp(min_w, max_w);
    let height = rect.height.clamp(min_h, max_h);
    let x = if host.0 > 0.0 {
        rect.x.clamp(0.0, (host.0 - width).max(0.0))
    } else {
        rect.x
    };
    let y = if host.1 > 0.0 {
        rect.y.clamp(0.0, (host.1 - height).max(0.0))
    } else {
        rect.y
    };
    Rect::new(x, y, width, height)
}

fn resize_panel_rect(
    origin: Rect,
    start: (f32, f32),
    point: (f32, f32),
    edges: ResizeEdges,
    limits: PanelLimits,
) -> Rect {
    let dx = point.0 - start.0;
    let dy = point.1 - start.1;
    let mut x = if edges.left { origin.x + dx } else { origin.x };
    let mut y = if edges.top { origin.y + dy } else { origin.y };
    let mut width = if edges.left {
        origin.width - dx
    } else if edges.right {
        origin.width + dx
    } else {
        origin.width
    };
    let mut height = if edges.top {
        origin.height - dy
    } else if edges.bottom {
        origin.height + dy
    } else {
        origin.height
    };
    let host = limits.host;
    let limit_w = if host.0 > 0.0 { host.0 } else { f32::INFINITY };
    let limit_h = if host.1 > 0.0 { host.1 } else { f32::INFINITY };
    let max_w = limits
        .max_width
        .unwrap_or(f32::INFINITY)
        .min(limit_w)
        .max(1.0);
    let max_h = limits
        .max_height
        .unwrap_or(f32::INFINITY)
        .min(limit_h)
        .max(1.0);
    let min_w = limits.min_width.min(max_w).max(1.0);
    let min_h = limits.min_height.min(max_h).max(1.0);
    width = width.clamp(min_w, max_w);
    height = height.clamp(min_h, max_h);
    if edges.left {
        x = origin.x + origin.width - width;
    }
    if edges.top {
        y = origin.y + origin.height - height;
    }
    if host.0 > 0.0 {
        if x < 0.0 {
            width += x;
            x = 0.0;
        }
        if x + width > host.0 {
            width = (host.0 - x).max(1.0);
        }
    }
    if host.1 > 0.0 {
        if y < 0.0 {
            height += y;
            y = 0.0;
        }
        if y + height > host.1 {
            height = (host.1 - y).max(1.0);
        }
    }
    Rect::new(x, y, width, height)
}

fn panel_changed_event(name: &str, rect: Rect, collapsed: bool) -> LayoutEvent {
    LayoutEvent::ActivePanelChanged {
        name: name.to_owned(),
        x: rect.x,
        y: rect.y,
        width: rect.width,
        height: rect.height,
        collapsed,
    }
}

/// 节点自己的控件名（容器 / 静态文字没有名字）。
fn node_control_name(node: &Node) -> Option<&str> {
    match node {
        Node::Button { name, .. }
        | Node::TextEdit { name, .. }
        | Node::TextBox { name, .. }
        | Node::CheckBox { name, .. }
        | Node::Switch { name, .. }
        | Node::CheckBoxWithLabel { name, .. }
        | Node::SwitchWithLabel { name, .. }
        | Node::NumericSlideRail { name, .. }
        | Node::ButtonSlideRail { name, .. }
        | Node::HintBox { name, .. }
        | Node::DropDownButton { name, .. }
        | Node::Custom { name }
        | Node::ListBox { name, .. }
        | Node::ScrollablePage { name, .. }
        | Node::ComboBox { name, .. }
        | Node::CalendarBox { name, .. }
        | Node::ColorBox { name, .. }
        | Node::FontBox { name, .. }
        | Node::Basket { name, .. }
        | Node::TileGrid { name, .. }
        | Node::RadioButton { name, .. }
        | Node::RadioButtonWithLabel { name, .. } => Some(name),
        Node::ActivePanel(spec) => Some(&spec.name),
        _ => None,
    }
}

fn collect_state(node: &ParsedNode, state: &mut LayoutState) {
    if !node.events.is_empty()
        && let Some(name) = node_control_name(&node.node)
    {
        state
            .event_handlers
            .insert(name.to_owned(), node.events.iter().cloned().collect());
    }
    match &node.node {
        Node::ListBox {
            name,
            items,
            selected,
            multiple,
            ..
        } => {
            state
                .lists
                .entry(name.clone())
                .or_insert_with(|| ListBoxState {
                    selected: selected.clone(),
                    multiple: *multiple,
                    ..ListBoxState::default()
                });
            if let BindingList::Static(items) = items {
                for (index, item) in items.iter().enumerate() {
                    let action = item
                        .action
                        .clone()
                        .unwrap_or_else(|| list_action(name, index));
                    state.actions.insert(action, (name.clone(), index));
                }
            }
        }
        Node::ButtonSlideRail {
            name,
            list,
            selected,
            ..
        } => {
            let selected = (*selected).min(list.len().saturating_sub(1));
            state
                .rails
                .entry(name.clone())
                .or_insert_with(|| ButtonSlideRailState {
                    selected,
                    list: list.clone(),
                });
        }
        Node::Basket {
            name,
            max_capacity,
            filter,
            ..
        } => {
            state
                .baskets
                .entry(name.clone())
                .or_insert_with(|| BasketEntry::new(*max_capacity, filter.clone()));
        }
        Node::TileGrid { name, .. } => {
            state.tile_grids.entry(name.clone()).or_default();
        }
        Node::Stack { children, .. }
        | Node::Panel { children, .. }
        | Node::ScrollablePage { children, .. } => {
            for child in children {
                collect_state(child, state);
            }
        }
        Node::Table(table) => {
            if let BindingList::Static(cells) = &table.header {
                for cell in cells {
                    collect_table_cell_state(cell, state);
                }
            }
            if let BindingList::Static(rows) = &table.rows {
                for cells in rows {
                    for cell in cells {
                        collect_table_cell_state(cell, state);
                    }
                }
            }
            if let Some(template) = &table.row_template {
                for cell in template {
                    collect_table_cell_state(cell, state);
                }
            }
        }
        _ => {}
    }
}

fn collect_table_cell_state(cell: &TableCellSpec, state: &mut LayoutState) {
    if let TableCellContent::Nodes(nodes) = &cell.content {
        for node in nodes {
            collect_state(node, state);
        }
    }
}

fn string_array_value_is_valid(value: &Value) -> bool {
    value
        .as_array()
        .is_some_and(|items| items.iter().all(Value::is_string))
}

fn list_items_value_is_valid(value: &Value) -> bool {
    value
        .as_array()
        .is_some_and(|items| items.iter().all(|item| parse_list_item(item, "").is_ok()))
}

fn table_cells_value_is_valid(value: &Value) -> bool {
    value
        .as_array()
        .is_some_and(|cells| cells.iter().all(|cell| parse_table_cell(cell, "").is_ok()))
}

fn table_rows_value_is_valid(value: &Value) -> bool {
    value
        .as_array()
        .is_some_and(|rows| rows.iter().all(table_cells_value_is_valid))
}

fn table_data_value_is_valid(value: &Value) -> bool {
    value
        .as_array()
        .is_some_and(|rows| rows.iter().all(Value::is_object))
}

fn tile_items_value_is_valid(value: &Value) -> bool {
    value.as_array().is_some_and(|items| {
        items.iter().enumerate().all(|(index, item)| {
            parse_tile_item(item, &format!("tile_grid.items[{index}]")).is_ok()
        })
    })
}

fn color_value_is_valid(value: &Value) -> bool {
    value.as_str().and_then(parse_color_token_text).is_some()
}

fn value_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn visit_text_bindings(text: &str, mut visit: impl FnMut(&str)) {
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            break;
        };
        let path = after[..end].trim();
        if !path.is_empty() {
            visit(path);
        }
        rest = &after[end + 2..];
    }
}

fn collect_text_bindings(text: &str, location: String, bindings: &mut Vec<Binding>) {
    visit_text_bindings(text, |path| {
        bindings.push(Binding {
            path: path.to_owned(),
            kind: BindingKind::Text,
            location: location.clone(),
        });
    });
}

fn collect_bool_binding(value: &BoolSpec, location: String, bindings: &mut Vec<Binding>) {
    if let BoolSpec::Binding(path) = value {
        bindings.push(Binding {
            path: path.clone(),
            kind: BindingKind::Bool,
            location,
        });
    }
}

fn collect_accessibility_binding(
    value: &AccessibilitySpec,
    location: String,
    bindings: &mut Vec<Binding>,
) {
    if let AccessibilitySpec::Binding(path) = value {
        bindings.push(Binding {
            path: path.clone(),
            kind: BindingKind::Accessibility,
            location,
        });
    }
}

fn collect_number_binding(value: &NumberSpec, location: String, bindings: &mut Vec<Binding>) {
    if let NumberSpec::Binding(path) = value {
        bindings.push(Binding {
            path: path.clone(),
            kind: BindingKind::Number,
            location,
        });
    }
}

fn collect_text_style_bindings(style: &TextStyleSpec, location: &str, bindings: &mut Vec<Binding>) {
    if let Some(ColorValueSpec::Binding(path)) = &style.color {
        bindings.push(Binding {
            path: path.clone(),
            kind: BindingKind::Color,
            location: format!("{location}.color"),
        });
    }
    if let Some(size) = &style.size {
        collect_number_binding(size, format!("{location}.size"), bindings);
    }
    if let Some(family) = &style.family {
        collect_text_bindings(family, format!("{location}.font_family"), bindings);
    }
}

fn collect_table_cell_bindings(
    cell: &TableCellSpec,
    location: String,
    bindings: &mut Vec<Binding>,
) {
    match &cell.content {
        TableCellContent::Text { text, .. } => collect_text_bindings(text, location, bindings),
        TableCellContent::Nodes(nodes) => {
            for node in nodes {
                collect_bindings(node, bindings);
            }
        }
    }
}

fn collect_bindings(node: &ParsedNode, bindings: &mut Vec<Binding>) {
    for (field, dimension) in [("width", &node.attrs.width), ("height", &node.attrs.height)] {
        if let Some(Dimension::Binding(path)) = dimension {
            bindings.push(Binding {
                path: path.clone(),
                kind: BindingKind::Number,
                location: format!("控件尺寸 {field}"),
            });
        }
    }
    collect_bool_binding(
        &node.visible,
        format!("{} 节点.visible", node.kind),
        bindings,
    );
    match &node.node {
        Node::Stack { children, .. } | Node::Panel { children, .. } => {
            for child in children {
                collect_bindings(child, bindings);
            }
        }
        Node::Text { text, style } => {
            collect_text_bindings(text, "label".to_owned(), bindings);
            collect_text_style_bindings(style, "label", bindings);
        }
        Node::TextBlock { text, style, .. } => {
            collect_text_bindings(text, "text_block".to_owned(), bindings);
            collect_text_style_bindings(style, "text_block", bindings);
        }
        Node::Image { src: Some(src), .. } => {
            collect_text_bindings(src, "image".to_owned(), bindings);
        }
        Node::Image { src: None, .. } => {}
        Node::Button {
            name,
            text,
            enabled,
            selected,
            ..
        } => {
            collect_text_bindings(text, format!("button {name}"), bindings);
            collect_bool_binding(enabled, format!("button {name}.enabled"), bindings);
            collect_bool_binding(selected, format!("button {name}.selected"), bindings);
        }
        Node::TextEdit {
            name,
            text,
            accessibility,
            ..
        } => {
            collect_text_bindings(text, format!("text_edit {name}"), bindings);
            collect_accessibility_binding(
                accessibility,
                format!("text_edit {name}.accessibility"),
                bindings,
            );
        }
        Node::TextBox {
            name,
            text,
            auto_wrap,
            accessibility,
            ..
        } => {
            collect_text_bindings(text, format!("text_box {name}"), bindings);
            collect_accessibility_binding(
                accessibility,
                format!("text_box {name}.accessibility"),
                bindings,
            );
            if let Some(auto_wrap) = auto_wrap {
                collect_bool_binding(auto_wrap, format!("text_box {name}.auto_wrap"), bindings);
            }
        }
        Node::RadioButton {
            name,
            value,
            enabled,
            ..
        } => {
            collect_bool_binding(value, format!("radio_button {name}.value"), bindings);
            collect_bool_binding(enabled, format!("radio_button {name}.enabled"), bindings);
        }
        Node::CheckBox {
            name,
            value,
            enabled,
            ..
        } => {
            collect_bool_binding(value, format!("check_box {name}.value"), bindings);
            collect_bool_binding(enabled, format!("check_box {name}.enabled"), bindings);
        }
        Node::Switch {
            name,
            value,
            enabled,
            ..
        } => {
            collect_bool_binding(value, format!("switch {name}.value"), bindings);
            collect_bool_binding(enabled, format!("switch {name}.enabled"), bindings);
        }
        Node::CheckBoxWithLabel {
            name,
            value,
            enabled,
            label,
            ..
        } => {
            collect_bool_binding(
                value,
                format!("check_box_with_label {name}.value"),
                bindings,
            );
            collect_bool_binding(
                enabled,
                format!("check_box_with_label {name}.enabled"),
                bindings,
            );
            collect_text_bindings(
                &label.text,
                format!("check_box_with_label {name}.text"),
                bindings,
            );
            collect_text_style_bindings(
                &label.style,
                &format!("check_box_with_label {name}"),
                bindings,
            );
        }
        Node::RadioButtonWithLabel {
            name,
            value,
            enabled,
            label,
            ..
        } => {
            collect_bool_binding(
                value,
                format!("radio_button_with_label {name}.value"),
                bindings,
            );
            collect_bool_binding(
                enabled,
                format!("radio_button_with_label {name}.enabled"),
                bindings,
            );
            collect_text_bindings(
                &label.text,
                format!("radio_button_with_label {name}.text"),
                bindings,
            );
            collect_text_style_bindings(
                &label.style,
                &format!("radio_button_with_label {name}"),
                bindings,
            );
        }
        Node::SwitchWithLabel {
            name,
            value,
            enabled,
            label,
            ..
        } => {
            collect_bool_binding(value, format!("switch_with_label {name}.value"), bindings);
            collect_bool_binding(
                enabled,
                format!("switch_with_label {name}.enabled"),
                bindings,
            );
            collect_text_bindings(
                &label.text,
                format!("switch_with_label {name}.text"),
                bindings,
            );
            collect_text_style_bindings(
                &label.style,
                &format!("switch_with_label {name}"),
                bindings,
            );
        }
        Node::NumericSlideRail {
            name,
            maximum,
            value,
            enabled,
            ..
        } => {
            collect_number_binding(
                maximum,
                format!("numeric_slide_rail {name}.maximum"),
                bindings,
            );
            collect_number_binding(value, format!("numeric_slide_rail {name}.value"), bindings);
            collect_bool_binding(
                enabled,
                format!("numeric_slide_rail {name}.enabled"),
                bindings,
            );
        }
        Node::LoadingBar { style, value } => {
            if let LoadingBarStyleSpec::Binding(path) = style {
                bindings.push(Binding {
                    path: path.clone(),
                    kind: BindingKind::LoadingBarStyle,
                    location: "loading_bar.style".to_owned(),
                });
            }
            collect_number_binding(value, "loading_bar.value".to_owned(), bindings);
        }
        Node::DropDownButton {
            name,
            text,
            enabled,
            expanded,
            ..
        } => {
            collect_text_bindings(text, format!("drop_down_button {name}"), bindings);
            collect_bool_binding(
                enabled,
                format!("drop_down_button {name}.enabled"),
                bindings,
            );
            collect_bool_binding(
                expanded,
                format!("drop_down_button {name}.expanded"),
                bindings,
            );
        }
        Node::ListBox { name, items, .. } => match items {
            BindingList::Static(items) => {
                for (index, item) in items.iter().enumerate() {
                    collect_text_bindings(
                        &item.title,
                        format!("list_box {name}.items[{index}].title"),
                        bindings,
                    );
                    if let Some(detail) = &item.detail {
                        collect_text_bindings(
                            detail,
                            format!("list_box {name}.items[{index}].detail"),
                            bindings,
                        );
                    }
                }
            }
            BindingList::Binding(path) => bindings.push(Binding {
                path: path.clone(),
                kind: BindingKind::ListItems,
                location: format!("list_box {name}.items"),
            }),
        },
        Node::ScrollablePage { children, .. } => {
            for child in children {
                collect_bindings(child, bindings);
            }
        }
        Node::ComboBox {
            name,
            items,
            enabled,
            ..
        } => {
            collect_bool_binding(enabled, format!("combo_box {name}.enabled"), bindings);
            match items {
                BindingList::Static(items) => {
                    for (index, item) in items.iter().enumerate() {
                        collect_text_bindings(
                            item,
                            format!("combo_box {name}.items[{index}]"),
                            bindings,
                        );
                    }
                }
                BindingList::Binding(path) => bindings.push(Binding {
                    path: path.clone(),
                    kind: BindingKind::ComboItems,
                    location: format!("combo_box {name}.items"),
                }),
            }
        }
        Node::CalendarBox { name, enabled, .. } => {
            collect_bool_binding(enabled, format!("calendar_box {name}.enabled"), bindings);
        }
        Node::ColorBox {
            name,
            color,
            use_opacity,
        } => {
            if let Some(ColorSpec::Binding(path)) = color {
                bindings.push(Binding {
                    path: path.clone(),
                    kind: BindingKind::Text,
                    location: format!("color_box {name}.color"),
                });
            }
            collect_bool_binding(
                use_opacity,
                format!("color_box {name}.use_opacity"),
                bindings,
            );
        }
        Node::FontBox {
            name,
            family,
            size,
            bold,
            light,
            italic,
            underline,
            strike,
        } => {
            if let Some(family) = family {
                collect_text_bindings(family, format!("font_box {name}.family"), bindings);
            }
            if let Some(size) = size {
                collect_number_binding(size, format!("font_box {name}.size"), bindings);
            }
            for (field, value) in [
                ("bold", bold),
                ("light", light),
                ("italic", italic),
                ("underline", underline),
                ("strike", strike),
            ] {
                if let Some(value) = value {
                    collect_bool_binding(value, format!("font_box {name}.{field}"), bindings);
                }
            }
        }
        Node::ButtonSlideRail {
            name,
            text_size,
            enabled,
            ..
        } => {
            collect_bool_binding(
                enabled,
                format!("button_slide_rail {name}.enabled"),
                bindings,
            );
            if let Some(text_size) = text_size {
                collect_number_binding(
                    text_size,
                    format!("button_slide_rail {name}.text_size"),
                    bindings,
                );
            }
        }
        Node::TileGrid {
            name,
            items,
            grid_width,
            grid_height,
            tile_size,
            padding,
            text_size,
            ..
        } => {
            match items {
                BindingList::Static(_) => {}
                BindingList::Binding(path) => bindings.push(Binding {
                    path: path.clone(),
                    kind: BindingKind::TileItems,
                    location: format!("tile_grid {name}.items"),
                }),
            }
            for (field, value) in [
                ("grid_width", grid_width),
                ("grid_height", grid_height),
                ("tile_size", tile_size),
            ] {
                collect_number_binding(value, format!("tile_grid {name}.{field}"), bindings);
            }
            if let Some(padding) = padding {
                collect_number_binding(padding, format!("tile_grid {name}.padding"), bindings);
            }
            if let Some(text_size) = text_size {
                collect_number_binding(text_size, format!("tile_grid {name}.text_size"), bindings);
            }
        }
        Node::HintBox {
            name, hint_text, ..
        } => {
            collect_text_bindings(hint_text, format!("hint_box {name}"), bindings);
        }
        Node::Basket { name, text, .. } => {
            collect_text_bindings(text, format!("basket {name}"), bindings);
        }
        Node::Table(table) => {
            match &table.header {
                BindingList::Static(cells) => {
                    for (index, cell) in cells.iter().enumerate() {
                        collect_table_cell_bindings(
                            cell,
                            format!("table.header[{index}]"),
                            bindings,
                        );
                    }
                }
                BindingList::Binding(path) => bindings.push(Binding {
                    path: path.clone(),
                    kind: BindingKind::TableCells,
                    location: "table.header".to_owned(),
                }),
            }
            match &table.row_values {
                Some(BindingList::Binding(path)) => bindings.push(Binding {
                    path: path.clone(),
                    kind: BindingKind::TableData,
                    location: "table.rows".to_owned(),
                }),
                Some(BindingList::Static(_)) => {}
                None => match &table.rows {
                    BindingList::Static(rows) => {
                        for (row, cells) in rows.iter().enumerate() {
                            for (column, cell) in cells.iter().enumerate() {
                                collect_table_cell_bindings(
                                    cell,
                                    format!("table.rows[{row}][{column}]"),
                                    bindings,
                                );
                            }
                        }
                    }
                    BindingList::Binding(path) => bindings.push(Binding {
                        path: path.clone(),
                        kind: BindingKind::TableRows,
                        location: "table.rows".to_owned(),
                    }),
                },
            }
        }
        Node::Custom { .. } | Node::FlexSpacer | Node::Spacer => {}
        Node::ActivePanel(spec) => {
            if !spec.title.trim().is_empty() {
                collect_text_bindings(&spec.title, format!("active_panel {}", spec.name), bindings);
            }
        }
    }
}

fn validate_unique_names(node: &ParsedNode) -> Result<(), LayoutError> {
    fn walk(
        node: &ParsedNode,
        names: &mut HashSet<String>,
        radios: &mut HashMap<(String, u64), String>,
    ) -> Result<(), LayoutError> {
        let name = match &node.node {
            Node::ListBox { name, .. }
            | Node::ScrollablePage { name, .. }
            | Node::ComboBox { name, .. }
            | Node::CalendarBox { name, .. }
            | Node::ColorBox { name, .. }
            | Node::FontBox { name, .. }
            | Node::Basket { name, .. }
            | Node::TileGrid { name, .. }
            | Node::ButtonSlideRail { name, .. }
            | Node::HintBox { name, .. }
            | Node::ActivePanel(ActivePanelSpec { name, .. })
            | Node::Custom { name } => Some(name),
            _ => None,
        };
        if let Some(name) = name
            && !names.insert(name.clone())
        {
            return Err(LayoutError::new(format!(
                "控件名 {name} 重复（list_box / scrollable_page / combo_box / calendar_box / color_box / font_box / basket / tile_grid / custom 必须唯一）"
            )));
        }
        if let Node::RadioButton {
            name, group, index, ..
        }
        | Node::RadioButtonWithLabel {
            name, group, index, ..
        } = &node.node
            && let Some(previous) = radios.insert((group.clone(), *index), name.clone())
        {
            return Err(LayoutError::new(format!(
                "单选按钮 {name} 与 {previous} 的 group `{group}` / index {index} 重复"
            )));
        }
        match &node.node {
            Node::Stack { children, .. }
            | Node::Panel { children, .. }
            | Node::ScrollablePage { children, .. } => {
                for child in children {
                    walk(child, names, radios)?;
                }
            }
            Node::Table(table) => {
                let mut walk_cells = |cells: &[TableCellSpec]| -> Result<(), LayoutError> {
                    for cell in cells {
                        if let TableCellContent::Nodes(nodes) = &cell.content {
                            for node in nodes {
                                walk(node, names, radios)?;
                            }
                        }
                    }
                    Ok(())
                };
                if let BindingList::Static(cells) = &table.header {
                    walk_cells(cells)?;
                }
                if let BindingList::Static(rows) = &table.rows {
                    for cells in rows {
                        walk_cells(cells)?;
                    }
                }
                if let Some(template) = &table.row_template {
                    for (column, cell) in template.iter().enumerate() {
                        let mut cell = cell.clone();
                        prefix_table_cell(&mut cell, &format!("table.rows[0][{column}]/"));
                        walk_cells(std::slice::from_ref(&cell))?;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    walk(node, &mut HashSet::new(), &mut HashMap::new())
}

/// `list_box` 行模板只允许静态节点：没有命中、焦点或持久状态。
///
/// 行模板里的按钮 / 开关 / 编辑框即使画出来也收不到事件，所以这里在解析期
/// 直接报错，避免出现“看起来能点、实际没反应”的假控件。
fn validate_static_template(node: &ParsedNode, path: &str) -> Result<(), LayoutError> {
    match &node.node {
        Node::Stack { children, .. } | Node::Panel { children, .. } => {
            for (index, child) in children.iter().enumerate() {
                validate_static_template(child, &format!("{path}/children[{index}]"))?;
            }
            Ok(())
        }
        Node::Text { .. }
        | Node::TextBlock { .. }
        | Node::Image { .. }
        | Node::LoadingBar { .. }
        | Node::FlexSpacer
        | Node::Spacer => Ok(()),
        other => Err(LayoutError::new(format!(
            "{path} 只允许静态节点（label / text_block / image / loading_bar / panel / stem / spacer / flex_spacer），发现 {}；行内控件请改用 table，或把行直接放进 scrollable_page",
            node_type_name(other)
        ))),
    }
}

/// JSON 节点类型名；只用于报错信息。
fn node_type_name(node: &Node) -> &'static str {
    match node {
        Node::Stack { .. } => "stem",
        Node::Panel { .. } => "panel",
        Node::Text { .. } => "label",
        Node::TextBlock { .. } => "text_block",
        Node::Image { .. } => "image",
        Node::Button { .. } => "text_button",
        Node::TextEdit { .. } => "text_edit",
        Node::TextBox { .. } => "text_box",
        Node::RadioButton { .. } => "radio_button",
        Node::CheckBox { .. } => "check_box",
        Node::Switch { .. } => "switch",
        Node::CheckBoxWithLabel { .. } => "check_box_with_label",
        Node::RadioButtonWithLabel { .. } => "radio_button_with_label",
        Node::SwitchWithLabel { .. } => "switch_with_label",
        Node::NumericSlideRail { .. } => "numeric_slide_rail",
        Node::LoadingBar { .. } => "loading_bar",
        Node::ButtonSlideRail { .. } => "button_slide_rail",
        Node::DropDownButton { .. } => "drop_down_button",
        Node::FlexSpacer => "flex_spacer",
        Node::Custom { .. } => "custom",
        Node::ListBox { .. } => "list_box",
        Node::ScrollablePage { .. } => "scrollable_page",
        Node::HintBox { .. } => "hint_box",
        Node::ComboBox { .. } => "combo_box",
        Node::CalendarBox { .. } => "calendar_box",
        Node::ColorBox { .. } => "color_box",
        Node::FontBox { .. } => "font_box",
        Node::Basket { .. } => "basket",
        Node::TileGrid { .. } => "tile_grid",
        Node::ActivePanel(_) => "active_panel",
        Node::Table(_) => "table",
        Node::Spacer => "spacer",
    }
}

fn default_window() -> WindowSpec {
    WindowSpec {
        title: "CloudUI".to_owned(),
        size: (800.0, 600.0),
        title_bar: true,
        caption_height: None,
        corner_radius: 8.0,
        background: None,
        show_close: true,
        show_maximize: true,
        show_minimize: true,
        allow_resize: true,
        minimum_width: None,
        minimum_height: None,
        use_window_animation: false,
        window_animation_time: 220,
        close_hover_back_color: None,
        close_hover_fore_color: None,
        minimize_hover_back_color: None,
        minimize_hover_fore_color: None,
        maximize_hover_back_color: None,
        maximize_hover_fore_color: None,
    }
}

/// 窗口可选的尺寸属性：缺省或 `null` 表示空；写了必须是正数。
fn window_size_attr(
    object: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<f32>, LayoutError> {
    let Some(value) = object.get(key) else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    let size = number(value, &format!("window.{key}"))?;
    if size <= 0.0 {
        return Err(LayoutError::new(format!("window.{key} 必须是正数")));
    }
    Ok(Some(size))
}

fn parse_window(value: &Value) -> Result<WindowSpec, LayoutError> {
    let object = value
        .as_object()
        .ok_or_else(|| LayoutError::new("window 必须是对象"))?;
    allow_fields(
        object,
        "window",
        &[
            "title",
            "size",
            "title_bar",
            "caption_height",
            "corner_radius",
            "background",
            "show_close",
            "show_maximize",
            "show_minimize",
            "allow_resize",
            "minimum_width",
            "minimum_height",
            "use_window_animation",
            "window_animation_time",
            "close_hover_back_color",
            "close_hover_fore_color",
            "minimize_hover_back_color",
            "minimize_hover_fore_color",
            "maximize_hover_back_color",
            "maximize_hover_fore_color",
        ],
    )?;
    let title = object
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("CloudUI")
        .to_owned();
    let size = match object.get("size") {
        None => (800.0, 600.0),
        Some(value) => {
            let array = value
                .as_array()
                .filter(|array| array.len() == 2)
                .ok_or_else(|| LayoutError::new("window.size 必须是 [宽, 高]"))?;
            let width = number(&array[0], "window.size[0]")?;
            let height = number(&array[1], "window.size[1]")?;
            if width <= 0.0 || height <= 0.0 {
                return Err(LayoutError::new("window.size 必须是正数"));
            }
            (width, height)
        }
    };
    let title_bar = object
        .get("title_bar")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let caption_height = object
        .get("caption_height")
        .map(|value| number(value, "window.caption_height"))
        .transpose()?;
    let corner_radius = object
        .get("corner_radius")
        .map(|value| number(value, "window.corner_radius"))
        .transpose()?
        .unwrap_or(12.0);
    let use_window_animation = object
        .get("use_window_animation")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let window_animation_time = match object.get("window_animation_time") {
        None => 220,
        Some(value) => {
            let millis = number(value, "window.window_animation_time")?;
            if !millis.is_finite() || !(1.0..=60_000.0).contains(&millis) || millis.fract() != 0.0 {
                return Err(LayoutError::new(
                    "window.window_animation_time 必须是 1–60000 的整数毫秒",
                ));
            }
            millis as u32
        }
    };
    Ok(WindowSpec {
        title,
        size,
        title_bar,
        caption_height,
        corner_radius,
        background: color_attr(object, "background")?,
        use_window_animation,
        window_animation_time,
        show_close: required_bool(object, "show_close", "window.show_close")?,
        show_maximize: required_bool(object, "show_maximize", "window.show_maximize")?,
        show_minimize: required_bool(object, "show_minimize", "window.show_minimize")?,
        allow_resize: required_bool(object, "allow_resize", "window.allow_resize")?,
        minimum_width: window_size_attr(object, "minimum_width")?,
        minimum_height: window_size_attr(object, "minimum_height")?,
        close_hover_back_color: color_attr(object, "close_hover_back_color")?,
        close_hover_fore_color: color_attr(object, "close_hover_fore_color")?,
        minimize_hover_back_color: color_attr(object, "minimize_hover_back_color")?,
        minimize_hover_fore_color: color_attr(object, "minimize_hover_fore_color")?,
        maximize_hover_back_color: color_attr(object, "maximize_hover_back_color")?,
        maximize_hover_fore_color: color_attr(object, "maximize_hover_fore_color")?,
    })
}

fn parse_node(value: &Value) -> Result<ParsedNode, LayoutError> {
    let object = value
        .as_object()
        .ok_or_else(|| LayoutError::new("节点必须是对象"))?;
    let kind = object.get("type").and_then(Value::as_str).unwrap_or("stem");
    let allow_common = kind != "active_panel";
    let allowed: Option<&[&str]> = match kind {
        "page" | "stem" => Some(&["type", "layout", "padding", "children", "scroll"]),
        "panel" => Some(&[
            "type",
            "padding",
            "background",
            "radius",
            "border_width",
            "border_color",
            "children",
        ]),
        "text" | "label" => Some(&[
            "type",
            "text",
            "style",
            "color",
            "size",
            "weight",
            "italic",
            "font_family",
        ]),
        "text_block" => Some(&[
            "type",
            "text",
            "style",
            "color",
            "size",
            "weight",
            "italic",
            "font_family",
            "line_spacing",
            "auto_wrap",
            "max_lines",
            "ellipsis",
        ]),
        "text_button" | "button" => Some(&[
            "type",
            "name",
            "text",
            "enabled",
            "font_size",
            "background",
            "hover_background",
            "text_color",
            "hover_text_color",
            "selected",
            "selected_background",
            "selected_text_color",
        ]),
        "image" => Some(&["type", "src", "name"]),
        "text_edit" => Some(&[
            "type",
            "name",
            "text",
            "text_type",
            "accessibility",
            "integer_range",
            "placeholder",
            "font_family",
            "ligature",
            "max_length",
            "keep_selection_on_blur",
            "background",
            "selection_background",
            "selection_color",
            "opacity",
            "line_spacing",
        ]),
        "text_box" => Some(&[
            "type",
            "name",
            "text",
            "height",
            "auto_wrap",
            "accessibility",
            "placeholder",
            "font_family",
            "ligature",
            "max_length",
            "keep_selection_on_blur",
            "selection_background",
            "selection_color",
            "opacity",
            "line_spacing",
            "tab_key_function",
        ]),
        "list_box" => Some(&[
            "type",
            "name",
            "height",
            "max_visible_items",
            "items",
            "selected",
            "multiple",
            "subpage",
        ]),
        "scrollable_page" => Some(&[
            "type",
            "name",
            "height",
            "padding",
            "gap",
            "client_gap",
            "scrollbar",
            "subpage",
            "children",
        ]),
        "combo_box" | "combobox" | "combo" => Some(&[
            "type",
            "name",
            "items",
            "selected",
            "placeholder",
            "width",
            "editable",
            "enabled",
            "max_list_height",
            "max_visible_items",
        ]),
        "calendar_box" | "calendar" => Some(&[
            "type",
            "name",
            "selected",
            "width",
            "placeholder",
            "month_mode",
            "enabled",
        ]),
        "color_box" | "quick_color_box" => Some(&["type", "name", "color", "value", "use_opacity"]),
        "font_box" | "quick_font_box" => Some(&[
            "type",
            "name",
            "family",
            "size",
            "bold",
            "light",
            "italic",
            "underline",
            "strike",
        ]),
        "basket" => Some(&[
            "type",
            "name",
            "max_capacity",
            "filter",
            "border_color",
            "border_width",
            "border_dash",
            "fill_color",
            "text",
            "text_color",
            "text_font",
        ]),
        "active_panel" => Some(&[
            "type",
            "name",
            "title",
            "src",
            "x",
            "y",
            "width",
            "height",
            "min_width",
            "min_height",
            "max_width",
            "max_height",
            "collapsed",
        ]),
        "table" => Some(&[
            "type",
            "columns",
            "header",
            "rows",
            "row_template",
            "row_gap",
            "padding",
            "cell_padding",
            "header_background",
            "separator",
            "full_width",
            "cell_align",
        ]),
        "radio_button" | "radio" => Some(&["type", "name", "group", "index", "value", "enabled"]),
        "check_box" | "checkbox" => Some(&["type", "name", "value", "enabled"]),
        "switch" => Some(&["type", "name", "value", "enabled"]),
        "check_box_with_label" => Some(&[
            "type",
            "name",
            "value",
            "enabled",
            "text",
            "gap",
            "style",
            "color",
            "size",
            "weight",
            "italic",
            "font_family",
        ]),
        "radio_button_with_label" => Some(&[
            "type",
            "name",
            "group",
            "index",
            "value",
            "enabled",
            "text",
            "gap",
            "style",
            "color",
            "size",
            "weight",
            "italic",
            "font_family",
        ]),
        "switch_with_label" => Some(&[
            "type",
            "name",
            "value",
            "enabled",
            "text",
            "gap",
            "style",
            "color",
            "size",
            "weight",
            "italic",
            "font_family",
        ]),
        "numeric_slide_rail" | "slide_rail" => Some(&[
            "type", "name", "width", "minimum", "maximum", "value", "enabled",
        ]),
        "loading_bar" => Some(&["type", "style", "value"]),
        "button_slide_rail" => Some(&[
            "type",
            "name",
            "list",
            "selected",
            "border_color",
            "back_color",
            "slider_color",
            "selected_item_color",
            "normal_item_color",
            "text_size",
            "padding",
            "gap",
            "radius",
            "thumb_inset",
            "enabled",
        ]),
        "tile_grid" => Some(&[
            "type",
            "name",
            "items",
            "grid_width",
            "grid_height",
            "tile_size",
            "padding",
            "text_size",
            "hover_background",
            "hover_border",
            "hover_text",
        ]),
        "hint_box" => Some(&[
            "type",
            "name",
            "hint_text",
            "text",
            "hint_text_color",
            "hint_text_font",
            "shape_color",
        ]),
        "drop_down_button" | "dropdown_button" => Some(&[
            "type", "name", "text", "width", "editable", "enabled", "expanded",
        ]),
        "flex_spacer" => Some(&["type"]),
        "custom" => Some(&["type", "name"]),
        "spacer" => Some(&["type", "width", "height"]),
        _ => None,
    };
    if let Some(allowed) = allowed {
        allow_node_fields(object, kind, allowed, allow_common)?;
    }
    let attrs = if allow_common {
        parse_layout_attrs(object)?
    } else {
        LayoutAttrs::default()
    };
    let events = if allow_common {
        parse_events(object)?
    } else {
        Vec::new()
    };
    let visible = if allow_common {
        bool_spec_or(object, "visible", true)?
    } else {
        BoolSpec::Fixed(true)
    };
    let node = match kind {
        "page" | "stem" => parse_stack(object),
        "panel" => parse_panel(object),
        "text" | "label" => {
            let text = object
                .get("text")
                .and_then(Value::as_str)
                .ok_or_else(|| LayoutError::new("text / label 节点缺 text"))?;
            Ok(Node::Text {
                text: text.to_owned(),
                style: parse_text_style_spec(object, "text")?,
            })
        }
        "text_button" | "button" => {
            let name = required_name(object)?;
            let text = object
                .get("text")
                .and_then(Value::as_str)
                .ok_or_else(|| LayoutError::new("text_button 缺 text"))?;
            let font_size = optional_number(object, "font_size")?;
            if matches!(font_size, Some(size) if size <= 0.0) {
                return Err(LayoutError::new("text_button.font_size 必须大于 0"));
            }
            let color = |field: &str| -> Result<Option<ColorToken>, LayoutError> {
                object
                    .get(field)
                    .map(|value| parse_color_token(value, &format!("text_button.{field}")))
                    .transpose()
            };
            Ok(Node::Button {
                name,
                text: text.to_owned(),
                enabled: bool_spec_or(object, "enabled", true)?,
                font_size,
                background: color("background")?,
                hover_background: color("hover_background")?,
                text_color: color("text_color")?,
                hover_text_color: color("hover_text_color")?,
                selected: bool_spec_or(object, "selected", false)?,
                selected_background: color("selected_background")?,
                selected_text_color: color("selected_text_color")?,
            })
        }
        "image" => parse_image(object),
        "text_edit" => {
            let name = required_name(object)?;
            let text = object
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            Ok(Node::TextEdit {
                name,
                text,
                text_type: text_type_attr(object)?,
                accessibility: accessibility_attr(object, "text_edit")?,
                integer_range: integer_range_attr(object)?,
                placeholder: object
                    .get("placeholder")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                family: font_family_attr(object)?,
                ligature: bool_attr_or(object, "ligature", false)?,
                max_length: max_length_attr(object)?,
                keep_selection_on_blur: bool_attr(object, "keep_selection_on_blur")?,
                background: object
                    .get("background")
                    .map(|value| parse_color_token(value, "text_edit.background"))
                    .transpose()?,
                selection_background: color_attr(object, "selection_background")?,
                selection_color: color_attr(object, "selection_color")?,
                opacity: opacity_attr(object)?,
                line_spacing: line_spacing_attr(object)?,
            })
        }
        "text_box" => {
            let name = required_name(object)?;
            let text = object
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let auto_wrap = object
                .get("auto_wrap")
                .map(|value| parse_bool_spec(value, "text_box.auto_wrap"))
                .transpose()?;
            Ok(Node::TextBox {
                name,
                text,
                auto_wrap,
                accessibility: accessibility_attr(object, "text_box")?,
                placeholder: object
                    .get("placeholder")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                family: font_family_attr(object)?,
                ligature: bool_attr_or(object, "ligature", false)?,
                max_length: max_length_attr(object)?,
                keep_selection_on_blur: bool_attr(object, "keep_selection_on_blur")?,
                selection_background: color_attr(object, "selection_background")?,
                selection_color: color_attr(object, "selection_color")?,
                opacity: opacity_attr(object)?,
                line_spacing: line_spacing_attr(object)?,
                tab_key_function: tab_key_function_attr(object)?,
            })
        }
        "text_block" => {
            let text = object
                .get("text")
                .and_then(Value::as_str)
                .ok_or_else(|| LayoutError::new("text_block 缺 text"))?;
            let style = parse_text_style_spec(object, "text_block")?;
            let auto_wrap = object
                .get("auto_wrap")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let max_lines = object.get("max_lines").and_then(Value::as_u64).unwrap_or(0) as usize;
            let ellipsis = object
                .get("ellipsis")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            Ok(Node::TextBlock {
                text: text.to_owned(),
                style,
                auto_wrap,
                max_lines,
                ellipsis,
            })
        }
        "list_box" => parse_list_box(object),
        "scrollable_page" => parse_scrollable_page(object),
        "combo_box" | "combobox" | "combo" => parse_combo_box(object),
        "calendar_box" | "calendar" => parse_calendar_box(object),
        "color_box" | "quick_color_box" => parse_color_box(object),
        "font_box" | "quick_font_box" => parse_font_box(object),
        "basket" => parse_basket(object),
        "active_panel" => parse_active_panel(object),
        "table" => parse_table(object),
        "radio_button" | "radio" => parse_radio_button(object),
        "check_box" | "checkbox" => parse_check_box(object),
        "check_box_with_label" => parse_check_box_with_label(object),
        "radio_button_with_label" => parse_radio_button_with_label(object),
        "switch" => parse_switch(object),
        "switch_with_label" => parse_switch_with_label(object),
        "numeric_slide_rail" | "slide_rail" => parse_slide_rail(object),
        "loading_bar" => parse_loading_bar(object),
        "button_slide_rail" => parse_button_slide_rail(object),
        "tile_grid" => parse_tile_grid(object),
        "hint_box" => parse_hint_box(object),
        "drop_down_button" | "dropdown_button" => parse_drop_down_button(object),
        "flex_spacer" => Ok(Node::FlexSpacer),
        "custom" => {
            let name = required_name(object)?;
            Ok(Node::Custom { name })
        }
        "spacer" => Ok(Node::Spacer),
        other => Err(LayoutError::new(format!(
            "不支持的节点类型 {other}（支持 page / stem / panel / text / label / text_block / text_button / button / text_edit / text_box / radio_button / check_box / switch / check_box_with_label / radio_button_with_label / switch_with_label / numeric_slide_rail / loading_bar / button_slide_rail / tile_grid / hint_box / drop_down_button / basket / list_box / scrollable_page / combo_box / calendar_box / color_box / font_box / table / image / active_panel / flex_spacer / custom / spacer）"
        ))),
    }?;
    Ok(ParsedNode {
        attrs,
        visible,
        events,
        kind: kind.to_owned(),
        node,
    })
}

/// 节点上的 `events` 表：事件名 → 脚本处理器名。
fn parse_events(
    object: &serde_json::Map<String, Value>,
) -> Result<Vec<(String, String)>, LayoutError> {
    let Some(value) = object.get("events") else {
        return Ok(Vec::new());
    };
    let events = value
        .as_object()
        .ok_or_else(|| LayoutError::new("events 必须是对象"))?;
    events
        .iter()
        .map(|(name, handler)| {
            let handler = handler
                .as_str()
                .ok_or_else(|| LayoutError::new(format!("events.{name} 必须是字符串")))?;
            Ok((name.clone(), handler.to_owned()))
        })
        .collect()
}

fn allow_fields(
    object: &serde_json::Map<String, Value>,
    node: &str,
    allowed: &[&str],
) -> Result<(), LayoutError> {
    for key in object.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(LayoutError::new(format!(
                "{node} 不支持字段 {key}（支持：{}）",
                allowed.join(" / ")
            )));
        }
    }
    Ok(())
}

fn parse_image(object: &serde_json::Map<String, Value>) -> Result<Node, LayoutError> {
    let text = |field: &str| {
        object
            .get(field)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    match (text("src"), text("name")) {
        (Some(src), None) => Ok(Node::Image {
            src: Some(src),
            name: None,
        }),
        (None, Some(name)) => Ok(Node::Image {
            src: None,
            name: Some(name),
        }),
        (None, None) => Err(LayoutError::new("image 缺 src 或 name")),
        (Some(_), Some(_)) => Err(LayoutError::new("image 的 src 与 name 只能二选一")),
    }
}

fn parse_text_style(
    object: &serde_json::Map<String, Value>,
    node: &str,
) -> Result<TextStyle, LayoutError> {
    Ok(match object.get("style").and_then(Value::as_str) {
        None | Some("normal") => TextStyle::Normal,
        Some("muted") => TextStyle::Muted,
        Some("title") => TextStyle::Title,
        Some(other) => {
            return Err(LayoutError::new(format!(
                "{node}.style 只支持 normal / muted / title，读到 {other}"
            )));
        }
    })
}

fn parse_text_style_spec(
    object: &serde_json::Map<String, Value>,
    node: &str,
) -> Result<TextStyleSpec, LayoutError> {
    let style = if object.get("style").is_some() {
        Some(parse_text_style(object, node)?)
    } else {
        None
    };
    let color = object
        .get("color")
        .map(|value| {
            let field = format!("{node}.color");
            let text = value
                .as_str()
                .ok_or_else(|| LayoutError::new(format!("{field} 必须是主题色名或颜色字符串")))?;
            if let Some(path) = binding_path(text) {
                return Ok(ColorValueSpec::Binding(path.to_owned()));
            }
            parse_color_token_text(text)
                .map(ColorValueSpec::Fixed)
                .ok_or_else(|| {
                    LayoutError::new(format!("{field} 不是主题色名或 #RRGGBB / #AARRGGBB"))
                })
        })
        .transpose()?;
    let size = object
        .get("size")
        .map(|value| parse_number_spec(value, &format!("{node}.size")))
        .transpose()?;
    if matches!(size, Some(NumberSpec::Fixed(size)) if size <= 0.0) {
        return Err(LayoutError::new(format!("{node}.size 必须大于 0")));
    }
    let weight = object
        .get("weight")
        .map(|value| {
            value
                .as_u64()
                .filter(|weight| (100..=900).contains(weight))
                .map(|weight| weight as u16)
                .ok_or_else(|| LayoutError::new(format!("{node}.weight 必须是 100–900")))
        })
        .transpose()?;
    let italic = object
        .get("italic")
        .map(|value| {
            value
                .as_bool()
                .ok_or_else(|| LayoutError::new(format!("{node}.italic 必须是 bool")))
        })
        .transpose()?;
    let family = font_family_attr(object)?;
    let line_spacing = optional_number(object, "line_spacing")?;
    Ok(TextStyleSpec {
        style,
        color,
        size,
        weight,
        italic,
        family,
        line_spacing,
    })
}

fn parse_color_token(value: &Value, field: &str) -> Result<ColorToken, LayoutError> {
    let text = value
        .as_str()
        .ok_or_else(|| LayoutError::new(format!("{field} 必须是主题色名或颜色字符串")))?;
    parse_color_token_text(text)
        .ok_or_else(|| LayoutError::new(format!("{field} 不是主题色名或 #RRGGBB / #AARRGGBB")))
}

fn parse_list_box(object: &serde_json::Map<String, Value>) -> Result<Node, LayoutError> {
    let name = required_name(object)?;
    let height = optional_number(object, "height")?.unwrap_or(160.0);
    let max_visible_items = optional_index(object, "max_visible_items")?.unwrap_or(0);
    let items = parse_binding_list(
        object,
        "items",
        "list_box 缺 items 字段",
        "list_box.items",
        parse_list_item,
    )?;
    let multiple = bool_attr(object, "multiple")?;
    let selected = list_box_selected(object)?;
    if !multiple && selected.len() > 1 {
        return Err(LayoutError::new(
            "list_box.selected 在单选模式下只能写一个下标；复选请设置 multiple: true",
        ));
    }
    let subpage = object
        .get("subpage")
        .map(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| LayoutError::new("list_box.subpage 必须是文件路径字符串"))
        })
        .transpose()?;
    Ok(Node::ListBox {
        name,
        height,
        max_visible_items,
        items,
        selected,
        multiple,
        subpage,
        row_template: None,
    })
}

fn parse_list_item(item: &Value, field: &str) -> Result<ListItemSpec, LayoutError> {
    match item {
        Value::String(text) => Ok(ListItemSpec {
            title: text.clone(),
            detail: None,
            action: None,
        }),
        Value::Object(item) => {
            allow_fields(item, field, &["title", "text", "detail", "action"])?;
            let title = item
                .get("title")
                .or_else(|| item.get("text"))
                .and_then(Value::as_str)
                .ok_or_else(|| LayoutError::new(format!("{field} 缺 title")))?;
            let detail = item.get("detail").and_then(Value::as_str);
            let action = item
                .get("action")
                .and_then(Value::as_str)
                .filter(|action| !action.is_empty());
            Ok(ListItemSpec {
                title: title.to_owned(),
                detail: detail.map(str::to_owned),
                action: action.map(str::to_owned),
            })
        }
        _ => Err(LayoutError::new(format!(
            "{field} 必须是字符串或 {{ title, detail?, action? }} 对象"
        ))),
    }
}

fn parse_binding_list<T>(
    object: &serde_json::Map<String, Value>,
    field: &str,
    missing: &str,
    label: &str,
    parse_item: impl Fn(&Value, &str) -> Result<T, LayoutError>,
) -> Result<BindingList<T>, LayoutError> {
    let value = object.get(field).ok_or_else(|| LayoutError::new(missing))?;
    match value {
        Value::Array(items) => {
            let mut parsed = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                parsed.push(parse_item(item, &format!("{label}[{index}]"))?);
            }
            Ok(BindingList::Static(parsed))
        }
        Value::String(text) => {
            let path = binding_path(text).ok_or_else(|| {
                LayoutError::new(format!("{label} 必须是数组或 {{{{path}}}} 绑定"))
            })?;
            Ok(BindingList::Binding(path.to_owned()))
        }
        _ => Err(LayoutError::new(format!(
            "{label} 必须是数组或 {{{{path}}}} 绑定"
        ))),
    }
}

fn parse_scrollable_page(object: &serde_json::Map<String, Value>) -> Result<Node, LayoutError> {
    let name = required_name(object)?;
    let padding = optional_number(object, "padding")?;
    let gap = optional_number(object, "gap")?;
    let client_gap = optional_number(object, "client_gap")?;
    let scrollbar = object.get("scrollbar").and_then(Value::as_bool);
    let subpage = object
        .get("subpage")
        .map(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| LayoutError::new("scrollable_page.subpage 必须是文件路径字符串"))
        })
        .transpose()?;
    let children = if object.get("children").is_some() {
        parse_children(object)?
    } else {
        Vec::new()
    };
    if subpage.is_some() && !children.is_empty() {
        return Err(LayoutError::new(
            "scrollable_page 不能同时写 children 和 subpage；页面内容请放进 subpage 指向的文件",
        ));
    }
    if subpage.is_none() && object.get("children").is_none() {
        return Err(LayoutError::new(
            "scrollable_page 缺 children 或 subpage；页面内容必须放在子页面文件里",
        ));
    }
    Ok(Node::ScrollablePage {
        name,
        padding,
        gap,
        client_gap,
        scrollbar,
        subpage,
        children,
    })
}

fn parse_combo_box(object: &serde_json::Map<String, Value>) -> Result<Node, LayoutError> {
    let name = required_name(object)?;
    let items = parse_binding_list(
        object,
        "items",
        "combo_box 缺 items 字段",
        "combo_box.items",
        parse_combo_item,
    )?;
    let selected = optional_index(object, "selected")?;
    let placeholder = object
        .get("placeholder")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let width = optional_number(object, "width")?.unwrap_or(220.0);
    let editable = object
        .get("editable")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let enabled = bool_spec_or(object, "enabled", true)?;
    let max_list_height = optional_number(object, "max_list_height")?.unwrap_or(240.0);
    let max_visible_items = optional_index(object, "max_visible_items")?.unwrap_or(0);
    Ok(Node::ComboBox {
        name,
        items,
        selected,
        placeholder,
        width,
        editable,
        enabled,
        max_list_height,
        max_visible_items,
    })
}

fn parse_combo_item(item: &Value, field: &str) -> Result<String, LayoutError> {
    item.as_str()
        .map(str::to_owned)
        .ok_or_else(|| LayoutError::new(format!("{field} 必须是字符串")))
}

fn parse_calendar_box(object: &serde_json::Map<String, Value>) -> Result<Node, LayoutError> {
    let name = required_name(object)?;
    let selected = optional_date(object, "selected")?;
    let width = optional_number(object, "width")?.unwrap_or(220.0);
    let placeholder = object
        .get("placeholder")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let month_mode = object
        .get("month_mode")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let enabled = bool_spec_or(object, "enabled", true)?;
    Ok(Node::CalendarBox {
        name,
        selected,
        width,
        placeholder,
        month_mode,
        enabled,
    })
}

fn parse_color_box(object: &serde_json::Map<String, Value>) -> Result<Node, LayoutError> {
    let name = required_name(object)?;
    let color = match (object.get("color"), object.get("value")) {
        (Some(color), None) => Some(parse_color_spec(color, "color_box.color")?),
        (None, Some(value)) => Some(parse_color_spec(value, "color_box.value")?),
        (None, None) => None,
        (Some(_), Some(_)) => {
            return Err(LayoutError::new("color_box 的 color 与 value 只能二选一"));
        }
    };
    let use_opacity = bool_spec_or(object, "use_opacity", false)?;
    Ok(Node::ColorBox {
        name,
        color,
        use_opacity,
    })
}

fn parse_color_spec(value: &Value, field: &str) -> Result<ColorSpec, LayoutError> {
    let text = value
        .as_str()
        .ok_or_else(|| LayoutError::new(format!("{field} 必须是颜色字符串")))?;
    if let Some(path) = binding_path(text) {
        return Ok(ColorSpec::Binding(path.to_owned()));
    }
    Rgba::from_hex(text)
        .map(ColorSpec::Fixed)
        .ok_or_else(|| LayoutError::new(format!("{field} 必须是 #RRGGBB / #AARRGGBB 或绑定")))
}

fn parse_font_box(object: &serde_json::Map<String, Value>) -> Result<Node, LayoutError> {
    let name = required_name(object)?;
    let family = object
        .get("family")
        .map(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| LayoutError::new("font_box.family 必须是字符串"))
        })
        .transpose()?;
    let size = object
        .get("size")
        .map(|value| parse_number_spec(value, "font_box.size"))
        .transpose()?;
    let bool_field = |field: &str| -> Result<Option<BoolSpec>, LayoutError> {
        object
            .get(field)
            .map(|value| parse_bool_spec(value, &format!("font_box.{field}")))
            .transpose()
    };
    Ok(Node::FontBox {
        name,
        family,
        size,
        bold: bool_field("bold")?,
        light: bool_field("light")?,
        italic: bool_field("italic")?,
        underline: bool_field("underline")?,
        strike: bool_field("strike")?,
    })
}

fn parse_active_panel(object: &serde_json::Map<String, Value>) -> Result<Node, LayoutError> {
    let name = required_name(object)?;
    let src = object
        .get("src")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|src| !src.is_empty())
        .ok_or_else(|| LayoutError::new(format!("active_panel {name} 缺 src")))?
        .to_owned();
    let title = object
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let number = |field: &str, default: f32| -> Result<f32, LayoutError> {
        Ok(optional_number(object, field)?.unwrap_or(default))
    };
    let width = number("width", 360.0)?;
    let height = number("height", 260.0)?;
    if width <= 0.0 || height <= 0.0 {
        return Err(LayoutError::new(format!(
            "active_panel {name} 的宽高必须大于 0"
        )));
    }
    let min_width = number("min_width", 160.0)?;
    let min_height = number("min_height", 80.0)?;
    if min_width <= 0.0 || min_height <= 0.0 {
        return Err(LayoutError::new(format!(
            "active_panel {name} 的最小尺寸必须大于 0"
        )));
    }
    let max_width = optional_number(object, "max_width")?;
    let max_height = optional_number(object, "max_height")?;
    if let Some(max) = max_width
        && max < min_width
    {
        return Err(LayoutError::new(format!(
            "active_panel {name} 的 min_width 大于 max_width"
        )));
    }
    if let Some(max) = max_height
        && max < min_height
    {
        return Err(LayoutError::new(format!(
            "active_panel {name} 的 min_height 大于 max_height"
        )));
    }
    Ok(Node::ActivePanel(ActivePanelSpec {
        name,
        title,
        src,
        x: number("x", 24.0)?,
        y: number("y", 24.0)?,
        width,
        height,
        min_width,
        min_height,
        max_width,
        max_height,
        collapsed: object
            .get("collapsed")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    }))
}

fn parse_table(object: &serde_json::Map<String, Value>) -> Result<Node, LayoutError> {
    let columns = match object.get("columns") {
        None => vec![GridTrack::Fraction(1.0)],
        Some(value) => {
            let columns = value
                .as_array()
                .ok_or_else(|| LayoutError::new("table.columns 必须是数组"))?;
            if columns.is_empty() {
                return Err(LayoutError::new("table.columns 不能为空"));
            }
            columns
                .iter()
                .enumerate()
                .map(|(index, value)| parse_track(value, &format!("table.columns[{index}]")))
                .collect::<Result<Vec<_>, _>>()?
        }
    };
    let header = if object.get("header").is_some() {
        parse_binding_list(object, "header", "", "table.header", parse_table_cell)?
    } else {
        BindingList::Static(Vec::new())
    };
    let row_template = match object.get("row_template") {
        None => None,
        Some(value) => {
            let cells = parse_table_template_cells(value, "table.row_template")?;
            if cells.is_empty() {
                return Err(LayoutError::new("table.row_template 不能为空"));
            }
            let total_span: usize = cells.iter().map(|cell| cell.span).sum();
            if total_span > columns.len() {
                return Err(LayoutError::new(format!(
                    "table.row_template 总列数 {total_span} 超过 columns 的 {} 列",
                    columns.len()
                )));
            }
            Some(cells)
        }
    };
    let (rows, row_values) = if row_template.is_some() {
        (
            BindingList::Static(Vec::new()),
            Some(parse_table_row_values(object)?),
        )
    } else {
        (
            parse_binding_list(
                object,
                "rows",
                "table 缺 rows 字段",
                "table.rows",
                parse_table_cells,
            )?,
            None,
        )
    };
    Ok(Node::Table(TableSpec {
        columns,
        header,
        rows,
        row_template,
        row_values,
        row_gap: optional_number(object, "row_gap")?,
        padding: optional_number(object, "padding")?,
        cell_padding: optional_number(object, "cell_padding")?,
        header_background: object
            .get("header_background")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        separator: object
            .get("separator")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        full_width: object
            .get("full_width")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        cell_justify: match object.get("cell_align").and_then(Value::as_str) {
            None | Some("start") => Justify::Start,
            Some("center") => Justify::Center,
            Some("end") => Justify::End,
            Some(other) => {
                return Err(LayoutError::new(format!(
                    "table.cell_align 只支持 start / center / end，发现 {other}"
                )));
            }
        },
    }))
}

fn parse_table_cells(value: &Value, field: &str) -> Result<Vec<TableCellSpec>, LayoutError> {
    parse_table_cells_with(value, field, true)
}

fn parse_table_template_cells(
    value: &Value,
    field: &str,
) -> Result<Vec<TableCellSpec>, LayoutError> {
    parse_table_cells_with(value, field, false)
}

fn parse_table_cells_with(
    value: &Value,
    field: &str,
    prefix_nodes: bool,
) -> Result<Vec<TableCellSpec>, LayoutError> {
    let cells = value
        .as_array()
        .ok_or_else(|| LayoutError::new(format!("{field} 必须是数组")))?;
    cells
        .iter()
        .enumerate()
        .map(|(index, cell)| {
            parse_table_cell_with(cell, &format!("{field}[{index}]"), prefix_nodes)
        })
        .collect()
}

fn parse_table_row_values(
    object: &serde_json::Map<String, Value>,
) -> Result<BindingList<Value>, LayoutError> {
    let value = object
        .get("rows")
        .ok_or_else(|| LayoutError::new("table 缺 rows 字段"))?;
    match value {
        Value::String(text) => {
            let path = binding_path(text).ok_or_else(|| {
                LayoutError::new("table 使用 row_template 时 rows 必须是 {{path}} 绑定")
            })?;
            Ok(BindingList::Binding(path.to_owned()))
        }
        Value::Array(items) => Ok(BindingList::Static(items.clone())),
        _ => Err(LayoutError::new(
            "table 使用 row_template 时 rows 必须是对象数组或 {{path}} 绑定",
        )),
    }
}

fn parse_table_cell(value: &Value, field: &str) -> Result<TableCellSpec, LayoutError> {
    parse_table_cell_with(value, field, true)
}

fn parse_table_cell_with(
    value: &Value,
    field: &str,
    prefix_nodes: bool,
) -> Result<TableCellSpec, LayoutError> {
    match value {
        Value::String(text) => Ok(TableCellSpec {
            content: TableCellContent::Text {
                text: text.clone(),
                style: None,
            },
            span: 1,
        }),
        Value::Object(cell) => {
            let span = table_cell_span(cell, field)?;
            if let Some(nodes) = cell.get("cell") {
                allow_fields(cell, field, &["cell", "span"])?;
                return Ok(TableCellSpec {
                    content: TableCellContent::Nodes(parse_table_cell_nodes_with(
                        nodes,
                        field,
                        prefix_nodes,
                    )?),
                    span,
                });
            }
            if cell.contains_key("type") {
                let mut node = parse_node(value)?;
                if prefix_nodes {
                    prefix_node(&mut node, &format!("{field}/"));
                }
                return Ok(TableCellSpec {
                    content: TableCellContent::Nodes(vec![node]),
                    span: 1,
                });
            }
            allow_fields(cell, field, &["text", "style", "span"])?;
            let text = cell
                .get("text")
                .and_then(Value::as_str)
                .ok_or_else(|| LayoutError::new(format!("{field} 缺 text")))?;
            let style = if cell.get("style").is_some() {
                Some(parse_text_style(cell, field)?)
            } else {
                None
            };
            Ok(TableCellSpec {
                content: TableCellContent::Text {
                    text: text.to_owned(),
                    style,
                },
                span,
            })
        }
        _ => Err(LayoutError::new(format!(
            "{field} 必须是字符串、{{ text, style?, span? }}、{{ cell, span? }} 或节点对象"
        ))),
    }
}

fn table_cell_span(
    cell: &serde_json::Map<String, Value>,
    field: &str,
) -> Result<usize, LayoutError> {
    match cell.get("span") {
        None => Ok(1),
        Some(value) => value
            .as_u64()
            .filter(|span| *span > 0)
            .map(|span| span as usize)
            .ok_or_else(|| LayoutError::new(format!("{field}.span 必须是正整数"))),
    }
}

fn parse_table_cell_nodes_with(
    value: &Value,
    field: &str,
    prefix_nodes: bool,
) -> Result<Vec<ParsedNode>, LayoutError> {
    let values: Vec<&Value> = match value {
        Value::Array(items) if !items.is_empty() => items.iter().collect(),
        Value::Array(_) => {
            return Err(LayoutError::new(format!("{field}.cell 数组不能为空")));
        }
        Value::Object(_) => vec![value],
        _ => {
            return Err(LayoutError::new(format!(
                "{field}.cell 必须是节点数组或单个节点对象"
            )));
        }
    };
    let prefix = format!("{field}/");
    let mut nodes = Vec::with_capacity(values.len());
    for (index, item) in values.iter().enumerate() {
        let mut node = parse_node(item)
            .map_err(|error| LayoutError::new(format!("{field}.cell[{index}]：{error}")))?;
        if prefix_nodes {
            prefix_node(&mut node, &prefix);
        }
        nodes.push(node);
    }
    Ok(nodes)
}

fn parse_track(value: &Value, field: &str) -> Result<GridTrack, LayoutError> {
    if let Some(fixed) = value.as_f64() {
        let fixed = fixed as f32;
        if !fixed.is_finite() || fixed < 0.0 {
            return Err(LayoutError::new(format!("{field} 必须是正数")));
        }
        return Ok(GridTrack::Fixed(fixed));
    }
    let text = value
        .as_str()
        .map(str::trim)
        .ok_or_else(|| LayoutError::new(format!("{field} 必须是数字或列宽字符串")))?;
    if text.eq_ignore_ascii_case("auto") {
        return Ok(GridTrack::Auto);
    }
    if let Some(fraction) = text.strip_suffix("fr") {
        let fraction = fraction
            .trim()
            .parse::<f32>()
            .map_err(|_| LayoutError::new(format!("{field} 的 fr 值不是数字：{text}")))?;
        if !fraction.is_finite() || fraction < 0.0 {
            return Err(LayoutError::new(format!("{field} 的 fr 值必须是非负数")));
        }
        return Ok(GridTrack::Fraction(fraction));
    }
    if let Some(percent) = text.strip_suffix('%') {
        let percent = percent
            .trim()
            .parse::<f32>()
            .map_err(|_| LayoutError::new(format!("{field} 的百分比不是数字：{text}")))?;
        if !(0.0..=100.0).contains(&percent) {
            return Err(LayoutError::new(format!("{field} 的百分比必须在 0–100")));
        }
        return Ok(GridTrack::Percent(percent / 100.0));
    }
    let fixed = text
        .parse::<f32>()
        .map_err(|_| LayoutError::new(format!("{field} 不是合法列宽：{text}")))?;
    if !fixed.is_finite() || fixed < 0.0 {
        return Err(LayoutError::new(format!("{field} 必须是正数")));
    }
    Ok(GridTrack::Fixed(fixed))
}

fn optional_number(
    object: &serde_json::Map<String, Value>,
    field: &str,
) -> Result<Option<f32>, LayoutError> {
    object
        .get(field)
        .map(|value| number(value, field))
        .transpose()
}

fn optional_index(
    object: &serde_json::Map<String, Value>,
    field: &str,
) -> Result<Option<usize>, LayoutError> {
    let Some(value) = object.get(field) else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    value
        .as_u64()
        .map(|index| index as usize)
        .map(Some)
        .ok_or_else(|| LayoutError::new(format!("{field} 必须是非负整数")))
}

/// `list_box.selected`：非负整数或非负整数数组；去重并排序。
fn list_box_selected(object: &serde_json::Map<String, Value>) -> Result<Vec<usize>, LayoutError> {
    let Some(value) = object.get("selected") else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    let mut selected =
        match value {
            Value::Array(values) => {
                let mut selected = Vec::with_capacity(values.len());
                for (index, value) in values.iter().enumerate() {
                    selected.push(value.as_u64().map(|value| value as usize).ok_or_else(|| {
                        LayoutError::new(format!("list_box.selected[{index}] 必须是非负整数"))
                    })?);
                }
                selected
            }
            _ => vec![value.as_u64().map(|value| value as usize).ok_or_else(|| {
                LayoutError::new("list_box.selected 必须是非负整数或非负整数数组")
            })?],
        };
    selected.sort_unstable();
    selected.dedup();
    Ok(selected)
}

fn optional_date(
    object: &serde_json::Map<String, Value>,
    field: &str,
) -> Result<Option<CalendarDate>, LayoutError> {
    let Some(value) = object.get(field) else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    let text = value
        .as_str()
        .ok_or_else(|| LayoutError::new(format!("{field} 必须是 yyyy-MM-dd 字符串")))?;
    CalendarDate::from_iso(text)
        .map(Some)
        .ok_or_else(|| LayoutError::new(format!("{field} 不是合法日期：{text}")))
}

fn parse_bool_spec(value: &Value, field: &str) -> Result<BoolSpec, LayoutError> {
    match value {
        Value::Bool(value) => Ok(BoolSpec::Fixed(*value)),
        Value::String(text) => {
            if let Some(path) = binding_path(text) {
                Ok(BoolSpec::Binding(path.to_owned()))
            } else if text.eq_ignore_ascii_case("true") {
                Ok(BoolSpec::Fixed(true))
            } else if text.eq_ignore_ascii_case("false") {
                Ok(BoolSpec::Fixed(false))
            } else {
                Err(LayoutError::new(format!(
                    "{field} 必须是 bool 或 {{{{path}}}} 绑定"
                )))
            }
        }
        _ => Err(LayoutError::new(format!(
            "{field} 必须是 bool 或 {{{{path}}}} 绑定"
        ))),
    }
}

fn parse_number_spec(value: &Value, field: &str) -> Result<NumberSpec, LayoutError> {
    if let Some(number) = value.as_f64() {
        return Ok(NumberSpec::Fixed(number as f32));
    }
    if let Some(text) = value.as_str() {
        if let Some(path) = binding_path(text) {
            return Ok(NumberSpec::Binding(path.to_owned()));
        }
        if let Ok(number) = text.parse::<f32>() {
            return Ok(NumberSpec::Fixed(number));
        }
    }
    Err(LayoutError::new(format!(
        "{field} 必须是数字或 {{{{path}}}} 绑定"
    )))
}

fn binding_path(text: &str) -> Option<&str> {
    let text = text.trim();
    let path = text.strip_prefix("{{")?.strip_suffix("}}")?.trim();
    (!path.is_empty()).then_some(path)
}

fn bool_spec_or(
    object: &serde_json::Map<String, Value>,
    field: &str,
    default: bool,
) -> Result<BoolSpec, LayoutError> {
    object
        .get(field)
        .map(|value| parse_bool_spec(value, field))
        .transpose()
        .map(|value| value.unwrap_or(BoolSpec::Fixed(default)))
}

fn parse_radio_button(object: &serde_json::Map<String, Value>) -> Result<Node, LayoutError> {
    let name = required_name(object)?;
    let group = object
        .get("group")
        .and_then(Value::as_str)
        .filter(|group| !group.is_empty())
        .unwrap_or(&name)
        .to_owned();
    let index = object.get("index").and_then(Value::as_u64).unwrap_or(0);
    let value = bool_spec_or(object, "value", false)?;
    let enabled = bool_spec_or(object, "enabled", true)?;
    Ok(Node::RadioButton {
        name,
        group,
        index,
        value,
        enabled,
    })
}

fn parse_check_box(object: &serde_json::Map<String, Value>) -> Result<Node, LayoutError> {
    let name = required_name(object)?;
    let value = bool_spec_or(object, "value", false)?;
    let enabled = bool_spec_or(object, "enabled", true)?;
    Ok(Node::CheckBox {
        name,
        value,
        enabled,
    })
}

fn parse_switch(object: &serde_json::Map<String, Value>) -> Result<Node, LayoutError> {
    let name = required_name(object)?;
    let value = bool_spec_or(object, "value", false)?;
    let enabled = bool_spec_or(object, "enabled", true)?;
    Ok(Node::Switch {
        name,
        value,
        enabled,
    })
}

fn parse_label_spec(
    object: &serde_json::Map<String, Value>,
    node: &str,
) -> Result<LabelSpec, LayoutError> {
    let text = object
        .get("text")
        .and_then(Value::as_str)
        .ok_or_else(|| LayoutError::new(format!("{node} 缺 text")))?;
    let style = parse_text_style_spec(object, node)?;
    Ok(LabelSpec {
        text: text.to_owned(),
        style,
    })
}

fn parse_label_gap(object: &serde_json::Map<String, Value>) -> Result<f32, LayoutError> {
    Ok(optional_number(object, "gap")?.unwrap_or(8.0).max(0.0))
}

fn parse_check_box_with_label(
    object: &serde_json::Map<String, Value>,
) -> Result<Node, LayoutError> {
    let name = required_name(object)?;
    Ok(Node::CheckBoxWithLabel {
        name,
        value: bool_spec_or(object, "value", false)?,
        enabled: bool_spec_or(object, "enabled", true)?,
        label: parse_label_spec(object, "check_box_with_label")?,
        gap: parse_label_gap(object)?,
    })
}

fn parse_radio_button_with_label(
    object: &serde_json::Map<String, Value>,
) -> Result<Node, LayoutError> {
    let name = required_name(object)?;
    let group = object
        .get("group")
        .and_then(Value::as_str)
        .filter(|group| !group.is_empty())
        .unwrap_or(&name)
        .to_owned();
    let index = object.get("index").and_then(Value::as_u64).unwrap_or(0);
    Ok(Node::RadioButtonWithLabel {
        name,
        group,
        index,
        value: bool_spec_or(object, "value", false)?,
        enabled: bool_spec_or(object, "enabled", true)?,
        label: parse_label_spec(object, "radio_button_with_label")?,
        gap: parse_label_gap(object)?,
    })
}

fn parse_switch_with_label(object: &serde_json::Map<String, Value>) -> Result<Node, LayoutError> {
    let name = required_name(object)?;
    Ok(Node::SwitchWithLabel {
        name,
        value: bool_spec_or(object, "value", false)?,
        enabled: bool_spec_or(object, "enabled", true)?,
        label: parse_label_spec(object, "switch_with_label")?,
        gap: parse_label_gap(object)?,
    })
}

fn parse_slide_rail(object: &serde_json::Map<String, Value>) -> Result<Node, LayoutError> {
    let name = required_name(object)?;
    let width = optional_number(object, "width")?.unwrap_or(160.0);
    let minimum = object.get("minimum").and_then(Value::as_i64).unwrap_or(0);
    let maximum = object
        .get("maximum")
        .map(|value| parse_number_spec(value, "numeric_slide_rail.maximum"))
        .transpose()?
        .unwrap_or(NumberSpec::Fixed(100.0));
    let value = object
        .get("value")
        .map(|value| parse_number_spec(value, "numeric_slide_rail.value"))
        .transpose()?
        .unwrap_or(NumberSpec::Fixed(minimum as f32));
    let enabled = bool_spec_or(object, "enabled", true)?;
    Ok(Node::NumericSlideRail {
        name,
        width,
        minimum,
        maximum,
        value,
        enabled,
    })
}

fn parse_loading_bar(object: &serde_json::Map<String, Value>) -> Result<Node, LayoutError> {
    let style = match object.get("style") {
        None => LoadingBarStyleSpec::Fixed(LoadingBarStyle::Progress),
        Some(Value::String(text)) => {
            if let Some(path) = binding_path(text) {
                LoadingBarStyleSpec::Binding(path.to_owned())
            } else {
                let style = LoadingBarStyle::from_name(text).ok_or_else(|| {
                    LayoutError::new(format!(
                        "loading_bar.style 只支持 progress / bounce，读到 {text}"
                    ))
                })?;
                LoadingBarStyleSpec::Fixed(style)
            }
        }
        Some(_) => {
            return Err(LayoutError::new(
                "loading_bar.style 必须是 progress / bounce 或 {{path}} 绑定",
            ));
        }
    };
    let value = object
        .get("value")
        .map(|value| parse_number_spec(value, "loading_bar.value"))
        .transpose()?
        .unwrap_or(NumberSpec::Fixed(0.0));
    if let NumberSpec::Fixed(value) = &value
        && (!value.is_finite() || *value < 0.0 || value.fract() != 0.0)
    {
        return Err(LayoutError::new("loading_bar.value 必须是非负整数"));
    }
    Ok(Node::LoadingBar { style, value })
}

fn parse_hint_font(value: &Value) -> Result<crate::hint_box::HintFont, LayoutError> {
    let object = value
        .as_object()
        .ok_or_else(|| LayoutError::new("hint_text_font 必须是对象 { name, size, style }"))?;
    allow_fields(
        object,
        "hint_text_font",
        &["name", "family", "size", "style"],
    )?;
    let name = object
        .get("name")
        .or_else(|| object.get("family"))
        .map(|value| {
            value
                .as_str()
                .ok_or_else(|| LayoutError::new("hint_text_font.name 必须是字符串"))
        })
        .transpose()?
        .filter(|name| !name.trim().is_empty())
        .map(str::to_owned);
    let size = object
        .get("size")
        .map(|value| number(value, "hint_text_font.size"))
        .transpose()?
        .unwrap_or(13.0);
    if size <= 0.0 {
        return Err(LayoutError::new("hint_text_font.size 必须是正数"));
    }
    let style = match object.get("style") {
        None => crate::hint_box::HintFontStyle::Normal,
        Some(value) => {
            let text = value
                .as_str()
                .ok_or_else(|| LayoutError::new("hint_text_font.style 必须是字符串"))?;
            crate::hint_box::HintFontStyle::parse(text).ok_or_else(|| {
                LayoutError::new("hint_text_font.style 只能是 normal / bold / italic / bold_italic")
            })?
        }
    };
    Ok(crate::hint_box::HintFont { name, size, style })
}

fn parse_basket_font(value: &Value) -> Result<BasketFont, LayoutError> {
    let object = value
        .as_object()
        .ok_or_else(|| LayoutError::new("text_font 必须是对象 { name, size, style }"))?;
    allow_fields(object, "text_font", &["name", "family", "size", "style"])?;
    if object.contains_key("name") && object.contains_key("family") {
        return Err(LayoutError::new("text_font 的 name 与 family 只能写一个"));
    }
    let name = object
        .get("name")
        .or_else(|| object.get("family"))
        .map(|value| {
            value
                .as_str()
                .ok_or_else(|| LayoutError::new("text_font.name 必须是字符串"))
        })
        .transpose()?
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned);
    let size = object
        .get("size")
        .map(|value| number(value, "text_font.size"))
        .transpose()?
        .unwrap_or(14.0);
    if !size.is_finite() || size <= 0.0 {
        return Err(LayoutError::new("text_font.size 必须是正数"));
    }
    let style = match object.get("style") {
        None => BasketFontStyle::Normal,
        Some(value) => {
            let text = value
                .as_str()
                .ok_or_else(|| LayoutError::new("text_font.style 必须是字符串"))?;
            BasketFontStyle::parse(text).ok_or_else(|| {
                LayoutError::new("text_font.style 只能是 normal / bold / italic / bold_italic")
            })?
        }
    };
    Ok(BasketFont { name, size, style })
}

fn parse_basket(object: &serde_json::Map<String, Value>) -> Result<Node, LayoutError> {
    let name = required_name(object)?;
    let max_capacity = match object.get("max_capacity") {
        None => 1,
        Some(value) => value
            .as_u64()
            .filter(|value| *value <= u64::from(u16::MAX))
            .ok_or_else(|| LayoutError::new("basket.max_capacity 必须是 0–65535 的整数"))?
            as u16,
    };
    let filter = match object.get("filter") {
        None => Vec::new(),
        Some(value) => {
            let values = value
                .as_array()
                .ok_or_else(|| LayoutError::new("basket.filter 必须是字符串数组"))?;
            let mut filter = Vec::with_capacity(values.len());
            for (index, item) in values.iter().enumerate() {
                let extension = item.as_str().ok_or_else(|| {
                    LayoutError::new(format!("basket.filter[{index}] 必须是字符串"))
                })?;
                let extension = extension.trim();
                if extension.is_empty() {
                    return Err(LayoutError::new(format!("basket.filter[{index}] 不能为空")));
                }
                filter.push(extension.to_owned());
            }
            filter
        }
    };
    let border_width = object
        .get("border_width")
        .map(|value| number(value, "basket.border_width"))
        .transpose()?
        .map(|width| width.max(0.0));
    let text = object
        .get("text")
        .map(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| LayoutError::new("basket.text 必须是字符串"))
        })
        .transpose()?
        .unwrap_or_default();
    let text_font = match object.get("text_font") {
        None => None,
        Some(Value::String(name)) => Some(BasketFont {
            name: (!name.trim().is_empty()).then(|| name.trim().to_owned()),
            ..BasketFont::default()
        }),
        Some(value) => Some(parse_basket_font(value)?),
    };
    Ok(Node::Basket {
        name,
        max_capacity,
        filter,
        border_color: object
            .get("border_color")
            .map(|value| parse_color_token(value, "basket.border_color"))
            .transpose()?,
        border_width,
        border_dash: bool_attr_or(object, "border_dash", true)?,
        fill_color: object
            .get("fill_color")
            .map(|value| parse_color_token(value, "basket.fill_color"))
            .transpose()?,
        text,
        text_color: object
            .get("text_color")
            .map(|value| parse_color_token(value, "basket.text_color"))
            .transpose()?,
        text_font,
    })
}

fn parse_hint_box(object: &serde_json::Map<String, Value>) -> Result<Node, LayoutError> {
    let name = required_name(object)?;
    let hint_text = object
        .get("hint_text")
        .or_else(|| object.get("text"))
        .and_then(Value::as_str)
        .ok_or_else(|| LayoutError::new("hint_box 缺 hint_text"))?
        .to_owned();
    let text_font = object
        .get("hint_text_font")
        .map(parse_hint_font)
        .transpose()?;
    Ok(Node::HintBox {
        name,
        hint_text,
        text_color: color_attr(object, "hint_text_color")?,
        text_font,
        shape_color: color_attr(object, "shape_color")?,
    })
}

fn parse_button_slide_rail(object: &serde_json::Map<String, Value>) -> Result<Node, LayoutError> {
    let name = required_name(object)?;
    let list = object
        .get("list")
        .and_then(Value::as_array)
        .ok_or_else(|| LayoutError::new("button_slide_rail 缺 list 数组"))?;
    if list.is_empty() {
        return Err(LayoutError::new("button_slide_rail.list 不能为空"));
    }
    let mut items = Vec::with_capacity(list.len());
    for (index, value) in list.iter().enumerate() {
        let text = value.as_str().ok_or_else(|| {
            LayoutError::new(format!("button_slide_rail.list[{index}] 必须是字符串"))
        })?;
        items.push(text.to_owned());
    }
    let selected = optional_index(object, "selected")?.unwrap_or(0);
    let text_size = object
        .get("text_size")
        .map(|value| parse_number_spec(value, "button_slide_rail.text_size"))
        .transpose()?;
    if matches!(text_size, Some(NumberSpec::Fixed(size)) if size <= 0.0) {
        return Err(LayoutError::new("button_slide_rail.text_size 必须大于 0"));
    }
    let optional_non_negative = |field: &str| -> Result<Option<f32>, LayoutError> {
        let value = optional_number(object, field)?;
        if matches!(value, Some(value) if value < 0.0) {
            return Err(LayoutError::new(format!(
                "button_slide_rail.{field} 不能为负"
            )));
        }
        Ok(value)
    };
    Ok(Node::ButtonSlideRail {
        name,
        list: items,
        selected,
        border_color: color_attr(object, "border_color")?,
        back_color: color_attr(object, "back_color")?,
        slider_color: color_attr(object, "slider_color")?,
        selected_item_color: color_attr(object, "selected_item_color")?,
        normal_item_color: color_attr(object, "normal_item_color")?,
        text_size,
        padding: optional_non_negative("padding")?,
        gap: optional_non_negative("gap")?,
        radius: optional_non_negative("radius")?,
        thumb_inset: optional_non_negative("thumb_inset")?,
        enabled: bool_spec_or(object, "enabled", true)?,
    })
}

fn parse_tile_grid(object: &serde_json::Map<String, Value>) -> Result<Node, LayoutError> {
    let name = required_name(object)?;
    let items = parse_binding_list(
        object,
        "items",
        "tile_grid 缺 items 字段",
        "tile_grid.items",
        parse_tile_item,
    )?;
    let positive = |field: &str| -> Result<NumberSpec, LayoutError> {
        let value = object
            .get(field)
            .ok_or_else(|| LayoutError::new(format!("tile_grid 缺 {field} 字段")))?;
        let spec = parse_number_spec(value, &format!("tile_grid.{field}"))?;
        if matches!(spec, NumberSpec::Fixed(value) if value <= 0.0) {
            return Err(LayoutError::new(format!("tile_grid.{field} 必须大于 0")));
        }
        Ok(spec)
    };
    let grid_width = positive("grid_width")?;
    let grid_height = positive("grid_height")?;
    let tile_size = positive("tile_size")?;
    let padding = object
        .get("padding")
        .map(|value| parse_number_spec(value, "tile_grid.padding"))
        .transpose()?;
    if matches!(padding, Some(NumberSpec::Fixed(value)) if value < 0.0) {
        return Err(LayoutError::new("tile_grid.padding 不能为负"));
    }
    let text_size = object
        .get("text_size")
        .map(|value| parse_number_spec(value, "tile_grid.text_size"))
        .transpose()?;
    if matches!(text_size, Some(NumberSpec::Fixed(value)) if value <= 0.0) {
        return Err(LayoutError::new("tile_grid.text_size 必须大于 0"));
    }
    Ok(Node::TileGrid {
        name,
        items,
        grid_width,
        grid_height,
        tile_size,
        padding,
        text_size,
        hover_background: object
            .get("hover_background")
            .map(|value| parse_color_token(value, "tile_grid.hover_background"))
            .transpose()?,
        hover_border: object
            .get("hover_border")
            .map(|value| parse_color_token(value, "tile_grid.hover_border"))
            .transpose()?,
        hover_text: object
            .get("hover_text")
            .map(|value| parse_color_token(value, "tile_grid.hover_text"))
            .transpose()?,
    })
}

fn parse_tile_item(value: &Value, field: &str) -> Result<TileItem, LayoutError> {
    let object = value
        .as_object()
        .ok_or_else(|| LayoutError::new(format!("{field} 必须是对象")))?;
    allow_fields(
        object,
        field,
        &["text", "x", "y", "slot", "selected", "kind"],
    )?;
    let text = object
        .get("text")
        .and_then(Value::as_str)
        .ok_or_else(|| LayoutError::new(format!("{field}.text 必须是字符串")))?;
    let x = number(
        object
            .get("x")
            .ok_or_else(|| LayoutError::new(format!("{field} 缺 x")))?,
        &format!("{field}.x"),
    )?;
    let y = number(
        object
            .get("y")
            .ok_or_else(|| LayoutError::new(format!("{field} 缺 y")))?,
        &format!("{field}.y"),
    )?;
    let slot = match object.get("slot").and_then(Value::as_str) {
        None | Some("candidate") => TileSlot::Candidate,
        Some("item_number") => TileSlot::ItemNumber,
        Some(other) => {
            return Err(LayoutError::new(format!(
                "{field}.slot 只支持 candidate / item_number，读到 {other}"
            )));
        }
    };
    let kind = match object.get("kind").and_then(Value::as_str) {
        None | Some("glyph") => TileKind::Glyph,
        Some("control") => TileKind::Control,
        Some(other) => {
            return Err(LayoutError::new(format!(
                "{field}.kind 只支持 glyph / control，读到 {other}"
            )));
        }
    };
    let selected = match object.get("selected") {
        None => false,
        Some(value) => value
            .as_bool()
            .ok_or_else(|| LayoutError::new(format!("{field}.selected 必须是 bool")))?,
    };
    Ok(TileItem {
        text: text.to_owned(),
        x,
        y,
        slot,
        selected,
        kind,
    })
}

fn parse_drop_down_button(object: &serde_json::Map<String, Value>) -> Result<Node, LayoutError> {
    let name = required_name(object)?;
    let text = object
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let width = optional_number(object, "width")?.unwrap_or(180.0);
    let editable = object
        .get("editable")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let enabled = bool_spec_or(object, "enabled", true)?;
    let expanded = bool_spec_or(object, "expanded", false)?;
    Ok(Node::DropDownButton {
        name,
        text,
        width,
        editable,
        enabled,
        expanded,
    })
}

fn parse_stack(object: &serde_json::Map<String, Value>) -> Result<Node, LayoutError> {
    let layout = parse_stack_layout(object)?;
    let children = parse_children(object)?;
    Ok(Node::Stack { layout, children })
}

/// `layout` 对象允许的字段；具体类型再各自校验。
const LAYOUT_FIELDS: &[&str] = &[
    "type",
    "direction",
    "wrap",
    "justify",
    "align",
    "gap",
    "padding",
    "columns",
    "rows",
    "row_gap",
    "column_gap",
    "min_item_width",
    "breakpoints",
];

fn parse_stack_layout(object: &serde_json::Map<String, Value>) -> Result<StackLayout, LayoutError> {
    let layout = match object.get("layout") {
        None => None,
        Some(Value::Object(layout)) => Some(layout),
        Some(_) => return Err(LayoutError::new("layout 必须是对象")),
    };
    if let Some(layout) = layout {
        allow_fields(layout, "layout", LAYOUT_FIELDS)?;
    }
    let kind = match layout
        .and_then(|layout| layout.get("type"))
        .and_then(Value::as_str)
    {
        None | Some("flex") => StackKind::Flex,
        Some("responsive") => StackKind::Responsive,
        Some("grid") => StackKind::Grid,
        Some(other) => {
            return Err(LayoutError::new(format!(
                "layout.type 只支持 flex / responsive / grid，读到 {other}"
            )));
        }
    };
    if let Some(layout) = layout {
        let invalid: &[&str] = match kind {
            StackKind::Flex => &["columns", "rows", "row_gap", "column_gap", "min_item_width"],
            StackKind::Responsive => &[
                "direction",
                "wrap",
                "columns",
                "rows",
                "row_gap",
                "column_gap",
            ],
            StackKind::Grid => &["direction", "wrap", "justify", "align"],
        };
        for field in invalid {
            if layout.contains_key(*field) {
                return Err(LayoutError::new(format!(
                    "layout.{field} 不能用于 {} 布局",
                    match kind {
                        StackKind::Flex => "flex",
                        StackKind::Responsive => "responsive",
                        StackKind::Grid => "grid",
                    }
                )));
            }
        }
    }
    let direction = match kind {
        StackKind::Responsive => Direction::Row,
        _ => parse_direction(layout)?,
    };
    let wrap = match kind {
        StackKind::Responsive => true,
        _ => layout
            .and_then(|layout| layout.get("wrap"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
    };
    let justify = parse_justify(layout)?;
    let align = parse_align(layout)?.unwrap_or(match direction {
        Direction::Row => Align::Center,
        Direction::Column => Align::Start,
    });
    let gap = parse_gap(layout, "layout.gap")?;
    let padding = parse_padding(object, layout)?;
    let mut columns = parse_columns(layout, kind)?;
    let rows = parse_rows(layout)?;
    let row_gap = layout
        .map(|layout| optional_number(layout, "row_gap"))
        .transpose()?
        .flatten();
    let column_gap = layout
        .map(|layout| optional_number(layout, "column_gap"))
        .transpose()?
        .flatten();
    let min_item_width = layout
        .map(|layout| optional_number(layout, "min_item_width"))
        .transpose()?
        .flatten();
    if let Some(width) = min_item_width
        && width < 0.0
    {
        return Err(LayoutError::new("layout.min_item_width 不能为负数"));
    }
    if kind == StackKind::Grid {
        let has_columns = layout.is_some_and(|layout| layout.contains_key("columns"));
        match min_item_width {
            Some(_) if has_columns => {
                return Err(LayoutError::new(
                    "layout.columns 与 min_item_width 只能给一个：自动列按最小列宽算，不再给列轨道",
                ));
            }
            Some(width) if width <= 0.0 => {
                return Err(LayoutError::new("grid 的 layout.min_item_width 必须是正数"));
            }
            Some(_) => columns = Vec::new(),
            None => {
                let auto = layout.is_some_and(|layout| {
                    matches!(layout.get("columns"), Some(Value::String(mode)) if mode == "auto")
                });
                if auto {
                    return Err(LayoutError::new(
                        "layout.columns = \"auto\" 需要同时给 min_item_width",
                    ));
                }
            }
        }
    }
    let breakpoints = parse_breakpoints(layout, kind)?;
    Ok(StackLayout {
        kind,
        direction,
        wrap,
        justify,
        align,
        gap,
        padding,
        columns,
        rows,
        row_gap,
        column_gap,
        min_item_width,
        breakpoints,
    })
}

fn parse_direction(
    layout: Option<&serde_json::Map<String, Value>>,
) -> Result<Direction, LayoutError> {
    match layout
        .and_then(|layout| layout.get("direction"))
        .and_then(Value::as_str)
    {
        None | Some("column") => Ok(Direction::Column),
        Some("row") => Ok(Direction::Row),
        Some(other) => Err(LayoutError::new(format!(
            "layout.direction 只支持 row / column，读到 {other}"
        ))),
    }
}

fn parse_justify(layout: Option<&serde_json::Map<String, Value>>) -> Result<Justify, LayoutError> {
    match layout
        .and_then(|layout| layout.get("justify"))
        .and_then(Value::as_str)
    {
        None | Some("start") => Ok(Justify::Start),
        Some("center") => Ok(Justify::Center),
        Some("end") => Ok(Justify::End),
        Some("space-between") => Ok(Justify::SpaceBetween),
        Some("space-around") => Ok(Justify::SpaceAround),
        Some("space-evenly") => Ok(Justify::SpaceEvenly),
        Some(other) => Err(LayoutError::new(format!(
            "layout.justify 只支持 start / center / end / space-between / space-around / space-evenly，读到 {other}"
        ))),
    }
}

fn parse_align(
    layout: Option<&serde_json::Map<String, Value>>,
) -> Result<Option<Align>, LayoutError> {
    match layout
        .and_then(|layout| layout.get("align"))
        .and_then(Value::as_str)
    {
        None => Ok(None),
        Some("start") => Ok(Some(Align::Start)),
        Some("center") => Ok(Some(Align::Center)),
        Some("end") => Ok(Some(Align::End)),
        Some("stretch") => Ok(Some(Align::Stretch)),
        Some(other) => Err(LayoutError::new(format!(
            "layout.align 只支持 start / center / end / stretch，读到 {other}"
        ))),
    }
}

fn parse_gap(
    layout: Option<&serde_json::Map<String, Value>>,
    field: &str,
) -> Result<f32, LayoutError> {
    Ok(layout
        .and_then(|layout| layout.get("gap"))
        .map(|value| number(value, field))
        .transpose()?
        .unwrap_or(0.0)
        .max(0.0))
}

fn parse_columns(
    layout: Option<&serde_json::Map<String, Value>>,
    kind: StackKind,
) -> Result<Vec<GridTrack>, LayoutError> {
    let Some(layout) = layout else {
        return Ok(if kind == StackKind::Grid {
            vec![GridTrack::Fraction(1.0)]
        } else {
            Vec::new()
        });
    };
    match layout.get("columns") {
        None => Ok(if kind == StackKind::Grid {
            vec![GridTrack::Fraction(1.0)]
        } else {
            Vec::new()
        }),
        Some(Value::String(mode)) if mode == "auto" => {
            if kind != StackKind::Grid {
                return Err(LayoutError::new("layout.columns 只有 grid 支持 \"auto\""));
            }
            Ok(Vec::new())
        }
        Some(Value::Array(columns)) => columns
            .iter()
            .enumerate()
            .map(|(index, value)| parse_track(value, &format!("layout.columns[{index}]")))
            .collect(),
        Some(value) => {
            let count = number(value, "layout.columns")?;
            if !count.is_finite() || count < 0.0 || count.fract() != 0.0 {
                return Err(LayoutError::new("layout.columns 必须是正整数或轨道数组"));
            }
            let count = count as usize;
            if count == 0 {
                return Err(LayoutError::new("layout.columns 不能为 0"));
            }
            Ok(vec![GridTrack::Fraction(1.0); count])
        }
    }
}

fn parse_rows(
    layout: Option<&serde_json::Map<String, Value>>,
) -> Result<Vec<GridTrack>, LayoutError> {
    let Some(layout) = layout else {
        return Ok(Vec::new());
    };
    let Some(rows) = layout.get("rows") else {
        return Ok(Vec::new());
    };
    let rows = rows
        .as_array()
        .ok_or_else(|| LayoutError::new("layout.rows 必须是轨道数组"))?;
    rows.iter()
        .enumerate()
        .map(|(index, value)| parse_track(value, &format!("layout.rows[{index}]")))
        .collect()
}

fn parse_breakpoints(
    layout: Option<&serde_json::Map<String, Value>>,
    kind: StackKind,
) -> Result<Vec<Breakpoint>, LayoutError> {
    let Some(layout) = layout else {
        return Ok(Vec::new());
    };
    let Some(breakpoints) = layout.get("breakpoints") else {
        return Ok(Vec::new());
    };
    let breakpoints = breakpoints
        .as_array()
        .ok_or_else(|| LayoutError::new("layout.breakpoints 必须是数组"))?;
    let mut parsed = Vec::with_capacity(breakpoints.len());
    for (index, value) in breakpoints.iter().enumerate() {
        let field = format!("layout.breakpoints[{index}]");
        let object = value
            .as_object()
            .ok_or_else(|| LayoutError::new(format!("{field} 必须是对象")))?;
        allow_fields(
            object,
            &field,
            &[
                "max_width",
                "direction",
                "wrap",
                "justify",
                "align",
                "gap",
                "padding",
                "columns",
                "rows",
                "row_gap",
                "column_gap",
                "min_item_width",
            ],
        )?;
        let max_width = object
            .get("max_width")
            .map(|value| number(value, &format!("{field}.max_width")))
            .transpose()?
            .ok_or_else(|| LayoutError::new(format!("{field}.max_width 是必填字段")))?;
        if max_width <= 0.0 {
            return Err(LayoutError::new(format!("{field}.max_width 必须是正数")));
        }
        let has = |field: &str| object.contains_key(field);
        match kind {
            StackKind::Grid
                if has("direction") || has("wrap") || has("justify") || has("align") =>
            {
                return Err(LayoutError::new(format!(
                    "{field} 在 grid 布局里不能覆盖 direction / wrap / justify / align"
                )));
            }
            StackKind::Flex if has("columns") || has("rows") || has("min_item_width") => {
                return Err(LayoutError::new(format!(
                    "{field} 在 flex 布局里不能覆盖 columns / rows / min_item_width"
                )));
            }
            StackKind::Responsive
                if has("direction") || has("wrap") || has("columns") || has("rows") =>
            {
                return Err(LayoutError::new(format!(
                    "{field} 在 responsive 布局里不能覆盖 direction / wrap / columns / rows"
                )));
            }
            _ => {}
        }
        let direction = if has("direction") {
            Some(parse_direction(Some(object))?)
        } else {
            None
        };
        let wrap =
            match object.get("wrap") {
                None => None,
                Some(value) => Some(value.as_bool().ok_or_else(|| {
                    LayoutError::new(format!("{field}.wrap 必须是 true / false"))
                })?),
            };
        let justify = if has("justify") {
            Some(parse_justify(Some(object))?)
        } else {
            None
        };
        let align = if has("align") {
            parse_align(Some(object))?
        } else {
            None
        };
        let gap = object
            .get("gap")
            .map(|value| number(value, &format!("{field}.gap")))
            .transpose()?;
        let padding = object
            .get("padding")
            .map(|value| number(value, &format!("{field}.padding")))
            .transpose()?;
        let columns = if has("columns") {
            Some(parse_columns(Some(object), kind)?)
        } else {
            None
        };
        let rows = if has("rows") {
            Some(parse_rows(Some(object))?)
        } else {
            None
        };
        let row_gap = optional_number(object, "row_gap")?;
        let column_gap = optional_number(object, "column_gap")?;
        let min_item_width = optional_number(object, "min_item_width")?;
        if let Some(width) = min_item_width
            && width < 0.0
        {
            return Err(LayoutError::new(format!(
                "{field}.min_item_width 不能为负数"
            )));
        }
        parsed.push(Breakpoint {
            max_width,
            direction,
            wrap,
            justify,
            align,
            gap,
            padding,
            columns,
            rows,
            row_gap,
            column_gap,
            min_item_width,
        });
    }
    parsed.sort_by(|a, b| b.max_width.total_cmp(&a.max_width));
    Ok(parsed)
}

fn parse_panel(object: &serde_json::Map<String, Value>) -> Result<Node, LayoutError> {
    let padding = object
        .get("padding")
        .map(|value| number(value, "padding"))
        .transpose()?;
    let background = object
        .get("background")
        .map(|value| parse_color_token(value, "panel.background"))
        .transpose()?;
    let radius = object
        .get("radius")
        .map(|value| number(value, "panel.radius"))
        .transpose()?
        .map(|value| value.max(0.0));
    let border_width = object
        .get("border_width")
        .map(|value| number(value, "panel.border_width"))
        .transpose()?
        .map(|value| value.max(0.0));
    let border_color = object
        .get("border_color")
        .map(|value| parse_color_token(value, "panel.border_color"))
        .transpose()?;
    let children = parse_children(object)?;
    Ok(Node::Panel {
        padding,
        background,
        radius,
        border_width,
        border_color,
        children,
    })
}

fn parse_padding(
    object: &serde_json::Map<String, Value>,
    layout: Option<&serde_json::Map<String, Value>>,
) -> Result<Edges, LayoutError> {
    let padding = object
        .get("padding")
        .or_else(|| layout.and_then(|layout| layout.get("padding")))
        .map(|value| number(value, "padding"))
        .transpose()?
        .unwrap_or(0.0)
        .max(0.0);
    Ok(Edges::all(padding))
}

fn parse_children(object: &serde_json::Map<String, Value>) -> Result<Vec<ParsedNode>, LayoutError> {
    let children = object
        .get("children")
        .and_then(Value::as_array)
        .ok_or_else(|| LayoutError::new("节点缺 children 数组"))?;
    children.iter().map(parse_node).collect()
}

/// 所有流式节点都允许的尺寸 / flex 字段。
const COMMON_NODE_FIELDS: &[&str] = &[
    "visible",
    "events",
    "width",
    "height",
    "min_width",
    "max_width",
    "min_height",
    "max_height",
    "grow",
    "shrink",
    "align_self",
    "column",
    "row",
    "column_span",
    "row_span",
];

fn allow_node_fields(
    object: &serde_json::Map<String, Value>,
    node: &str,
    allowed: &[&str],
    allow_common: bool,
) -> Result<(), LayoutError> {
    for key in object.keys() {
        if allowed.contains(&key.as_str())
            || (allow_common && COMMON_NODE_FIELDS.contains(&key.as_str()))
        {
            continue;
        }
        return Err(LayoutError::new(format!(
            "{node} 不支持字段 {key}（支持：{}）",
            allowed.join(" / ")
        )));
    }
    Ok(())
}

fn parse_layout_attrs(object: &serde_json::Map<String, Value>) -> Result<LayoutAttrs, LayoutError> {
    let width = object
        .get("width")
        .map(|value| parse_dimension(value, "width"))
        .transpose()?;
    let height = object
        .get("height")
        .map(|value| parse_dimension(value, "height"))
        .transpose()?;
    let min_width = optional_non_negative(object, "min_width")?;
    let max_width = optional_non_negative(object, "max_width")?;
    let min_height = optional_non_negative(object, "min_height")?;
    let max_height = optional_non_negative(object, "max_height")?;
    if let (Some(min), Some(max)) = (min_width, max_width)
        && min > max
    {
        return Err(LayoutError::new("min_width 不能大于 max_width"));
    }
    if let (Some(min), Some(max)) = (min_height, max_height)
        && min > max
    {
        return Err(LayoutError::new("min_height 不能大于 max_height"));
    }
    let grow = optional_non_negative(object, "grow")?;
    let shrink = optional_non_negative(object, "shrink")?;
    let align_self = match object.get("align_self").and_then(Value::as_str) {
        None => None,
        Some("start") => Some(Align::Start),
        Some("center") => Some(Align::Center),
        Some("end") => Some(Align::End),
        Some("stretch") => Some(Align::Stretch),
        Some(other) => {
            return Err(LayoutError::new(format!(
                "align_self 只支持 start / center / end / stretch，读到 {other}"
            )));
        }
    };
    let grid_column = optional_index(object, "column")?;
    let grid_row = optional_index(object, "row")?;
    let column_span = optional_index(object, "column_span")?;
    let row_span = optional_index(object, "row_span")?;
    if let Some(span) = column_span
        && span == 0
    {
        return Err(LayoutError::new("column_span 必须大于 0"));
    }
    if let Some(span) = row_span
        && span == 0
    {
        return Err(LayoutError::new("row_span 必须大于 0"));
    }
    Ok(LayoutAttrs {
        width,
        height,
        min_width,
        max_width,
        min_height,
        max_height,
        grow,
        shrink,
        align_self,
        grid_column,
        grid_row,
        column_span,
        row_span,
    })
}

fn parse_dimension(value: &Value, field: &str) -> Result<Dimension, LayoutError> {
    if let Some(number) = value.as_f64().filter(|value| value.is_finite()) {
        return Ok(Dimension::Fixed((number as f32).max(0.0)));
    }
    let Some(text) = value.as_str() else {
        return Err(LayoutError::new(format!(
            "{field} 必须是数字、百分比、auto 或 {{{{path}}}}"
        )));
    };
    let text = text.trim();
    if text.eq_ignore_ascii_case("auto") {
        return Ok(Dimension::Auto);
    }
    if let Some(percent) = text.strip_suffix('%') {
        let percent = percent
            .trim()
            .parse::<f32>()
            .map_err(|_| LayoutError::new(format!("{field} 百分比格式不正确")))?;
        if !(0.0..=100.0).contains(&percent) {
            return Err(LayoutError::new(format!("{field} 百分比必须在 0–100 之间")));
        }
        return Ok(Dimension::Percent(percent / 100.0));
    }
    if let Some(path) = binding_path(text) {
        return Ok(Dimension::Binding(path.to_owned()));
    }
    text.parse::<f32>()
        .map(|value| Dimension::Fixed(value.max(0.0)))
        .map_err(|_| LayoutError::new(format!("{field} 必须是数字、百分比、auto 或 {{{{path}}}}")))
}

fn optional_non_negative(
    object: &serde_json::Map<String, Value>,
    field: &str,
) -> Result<Option<f32>, LayoutError> {
    let value = object
        .get(field)
        .map(|value| number(value, field))
        .transpose()?;
    if let Some(value) = value
        && value < 0.0
    {
        return Err(LayoutError::new(format!("{field} 不能为负数")));
    }
    Ok(value)
}

fn required_name(object: &serde_json::Map<String, Value>) -> Result<String, LayoutError> {
    object
        .get("name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| LayoutError::new("控件缺 name"))
}

fn number(value: &Value, field: &str) -> Result<f32, LayoutError> {
    value
        .as_f64()
        .map(|value| value as f32)
        .filter(|value| value.is_finite())
        .ok_or_else(|| LayoutError::new(format!("{field} 必须是数字")))
}

/// 可选布尔属性；缺省 `false`。
fn bool_attr(object: &serde_json::Map<String, Value>, key: &str) -> Result<bool, LayoutError> {
    bool_attr_or(object, key, false)
}

/// 必填布尔属性；缺失或类型不对都报错。
fn required_bool(
    object: &serde_json::Map<String, Value>,
    key: &str,
    field: &str,
) -> Result<bool, LayoutError> {
    let value = object
        .get(key)
        .ok_or_else(|| LayoutError::new(format!("{field} 是必填字段")))?;
    value
        .as_bool()
        .ok_or_else(|| LayoutError::new(format!("{field} 必须是 true / false")))
}

fn bool_attr_or(
    object: &serde_json::Map<String, Value>,
    key: &str,
    default: bool,
) -> Result<bool, LayoutError> {
    match object.get(key) {
        Some(value) => value
            .as_bool()
            .ok_or_else(|| LayoutError::new(format!("{key} 必须是 true / false"))),
        None => Ok(default),
    }
}

fn font_family_attr(
    object: &serde_json::Map<String, Value>,
) -> Result<Option<String>, LayoutError> {
    let Some(value) = object.get("font_family") else {
        return Ok(None);
    };
    let family = value
        .as_str()
        .ok_or_else(|| LayoutError::new("font_family 必须是字符串"))?;
    Ok((!family.trim().is_empty()).then(|| family.to_owned()))
}

/// 可选颜色属性：`#AARRGGBB` 或 `#RRGGBB`。
fn color_attr(
    object: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<Color>, LayoutError> {
    let Some(value) = object.get(key) else {
        return Ok(None);
    };
    let text = value
        .as_str()
        .ok_or_else(|| LayoutError::new(format!("{key} 必须是颜色字符串")))?;
    parse_color(text)
        .map(Some)
        .ok_or_else(|| LayoutError::new(format!("{key} 颜色写法不对：要 #AARRGGBB 或 #RRGGBB")))
}

/// 可选不透明度（0.0 - 1.0，缺省 1.0）。
fn opacity_attr(object: &serde_json::Map<String, Value>) -> Result<u8, LayoutError> {
    let Some(value) = object.get("opacity") else {
        return Ok(255);
    };
    let opacity = number(value, "opacity")?;
    Ok((opacity.clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// 多行编辑框行间距（物理像素）；缺省 6。
fn line_spacing_attr(object: &serde_json::Map<String, Value>) -> Result<u16, LayoutError> {
    let Some(value) = object.get("line_spacing") else {
        return Ok(6);
    };
    let value = value
        .as_u64()
        .ok_or_else(|| LayoutError::new("line_spacing 必须是非负整数（物理像素）"))?;
    Ok(value.min(u16::MAX as u64) as u16)
}

/// 多行编辑框的 Tab 键行为；缺省 `focus`（切换焦点）。
/// 文本编辑框可接触性；缺省 `full`，也支持 `{{path}}` 绑定。
fn accessibility_attr(
    object: &serde_json::Map<String, Value>,
    node: &str,
) -> Result<AccessibilitySpec, LayoutError> {
    let Some(value) = object.get("accessibility") else {
        return Ok(AccessibilitySpec::Fixed(TextAccessibility::Full));
    };
    let text = value.as_str().ok_or_else(|| {
        LayoutError::new(format!(
            "{node}.accessibility 必须是字符串或 {{{{path}}}} 绑定"
        ))
    })?;
    if let Some(path) = binding_path(text) {
        return Ok(AccessibilitySpec::Binding(path.to_owned()));
    }
    TextAccessibility::from_name(text)
        .map(AccessibilitySpec::Fixed)
        .ok_or_else(|| {
            LayoutError::new(format!(
                "{node}.accessibility 只能是 full / read_only / disabled"
            ))
        })
}

fn tab_key_function_attr(
    object: &serde_json::Map<String, Value>,
) -> Result<TabKeyFunction, LayoutError> {
    let Some(value) = object.get("tab_key_function") else {
        return Ok(TabKeyFunction::Focus);
    };
    let text = value.as_str().ok_or_else(|| {
        LayoutError::new("text_box.tab_key_function 必须是字符串 focus / insert / indent")
    })?;
    match text {
        "focus" => Ok(TabKeyFunction::Focus),
        "insert" => Ok(TabKeyFunction::Insert),
        "indent" => Ok(TabKeyFunction::Indent),
        _ => Err(LayoutError::new(
            "text_box.tab_key_function 只能是 focus / insert / indent",
        )),
    }
}

fn max_length_attr(object: &serde_json::Map<String, Value>) -> Result<Option<usize>, LayoutError> {
    let Some(value) = object.get("max_length") else {
        return Ok(None);
    };
    let value = value
        .as_u64()
        .ok_or_else(|| LayoutError::new("max_length 必须是非负整数"))?;
    Ok((value > 0).then_some(value as usize))
}

fn text_type_attr(object: &serde_json::Map<String, Value>) -> Result<TextType, LayoutError> {
    let Some(value) = object.get("text_type") else {
        return Ok(TextType::PureText);
    };
    let index = value
        .as_u64()
        .and_then(|value| u8::try_from(value).ok())
        .and_then(TextType::from_index)
        .ok_or_else(|| LayoutError::new("text_type 必须是 0(纯文本)/1(数值)/2(密码)/3(富文本)"))?;
    Ok(index)
}

fn integer_range_attr(
    object: &serde_json::Map<String, Value>,
) -> Result<Option<(u32, u32)>, LayoutError> {
    let Some(value) = object.get("integer_range") else {
        return Ok(None);
    };
    let array = value
        .as_array()
        .filter(|array| array.len() == 2)
        .ok_or_else(|| LayoutError::new("integer_range 必须是 [min, max] 两个整数"))?;
    let min = array[0]
        .as_u64()
        .filter(|value| *value <= u64::from(u32::MAX))
        .ok_or_else(|| LayoutError::new("integer_range[0] 必须是非负整数"))? as u32;
    let max = array[1]
        .as_u64()
        .filter(|value| *value <= u64::from(u32::MAX))
        .ok_or_else(|| LayoutError::new("integer_range[1] 必须是非负整数"))? as u32;
    if min > max {
        return Err(LayoutError::new("integer_range 需要 min <= max"));
    }
    Ok(Some((min, max)))
}

/// 解析 `#AARRGGBB` / `#RRGGBB`（`#` 可省）。
fn parse_color(text: &str) -> Option<Color> {
    let hex = text.trim().trim_start_matches('#');
    let digits = u32::from_str_radix(hex, 16).ok()?;
    match hex.len() {
        8 => Some(Color::rgba(
            (digits >> 16) as u8,
            (digits >> 8) as u8,
            digits as u8,
            (digits >> 24) as u8,
        )),
        6 => Some(Color::rgb(
            (digits >> 16) as u8,
            (digits >> 8) as u8,
            digits as u8,
        )),
        _ => None,
    }
}

/// 把 `{{path.to.value}}` 换成数据里的值；缺失字段按空串处理并记警告。
fn resolve(text: &str, data: &Value) -> String {
    let mut output = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        output.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            output.push_str(&rest[start..]);
            return output;
        };
        let path = after[..end].trim();
        if let Some(value) = lookup(data, path) {
            output.push_str(&value);
        } else {
            tracing::warn!(path, "布局数据缺字段，按空串处理");
        }
        rest = &after[end + 2..];
    }
    output.push_str(rest);
    output
}

fn lookup_value<'a>(data: &'a Value, path: &str) -> Option<&'a Value> {
    let mut value = data;
    for part in path.split('.').filter(|part| !part.is_empty()) {
        value = match value {
            Value::Object(object) => object.get(part)?,
            Value::Array(array) => array.get(part.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(value)
}

fn lookup(data: &Value, path: &str) -> Option<String> {
    let value = lookup_value(data, path)?;
    Some(match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_minimal_layout() {
        let layout = AppLayout::parse(
            r##"{
                "version": 2,
                "window": {
                    "title": "T",
                    "size": [320, 200],
                    "show_close": true,
                    "show_maximize": true,
                    "show_minimize": true,
                    "allow_resize": true
                },
                "page": {
                    "layout": { "direction": "row", "gap": 8, "padding": 12 },
                    "children": [
                        { "type": "label", "text": "hi {{name}}" },
                        { "type": "text_button", "name": "go", "text": "Go" }
                    ]
                }
            }"##,
        )
        .expect("layout");
        let options = layout.window();
        assert_eq!(options.title, "T");
        assert_eq!(options.size, (320.0, 200.0));
        assert_eq!(options.caption_height, Some(36.0));
        assert!(options.show_close);
        assert!(options.show_maximize);
        assert!(options.show_minimize);
        assert!(options.allow_resize);
        assert!(!options.use_window_animation);
        assert_eq!(options.window_animation_time, 220);
    }

    #[test]
    fn window_animation_options_parse() {
        let layout = AppLayout::parse(
            r##"{
                "window": {
                    "title": "T",
                    "show_close": true,
                    "show_maximize": true,
                    "show_minimize": true,
                    "allow_resize": false,
                    "use_window_animation": true,
                    "window_animation_time": 320
                },
                "page": { "children": [] }
            }"##,
        )
        .expect("窗口动画布局");
        let options = layout.window();
        assert!(options.use_window_animation);
        assert_eq!(options.window_animation_time, 320);

        let bad = AppLayout::parse(
            r##"{
                "window": {
                    "show_close": true,
                    "show_maximize": true,
                    "show_minimize": true,
                    "allow_resize": false,
                    "window_animation_time": 0
                },
                "page": { "children": [] }
            }"##,
        );
        assert!(bad.is_err(), "0 毫秒应被拒绝");
    }

    #[test]
    fn window_button_hover_colors_parse_and_reach_title_bar() {
        let mut layout = AppLayout::parse(
            r##"{
                "window": {
                    "title": "T",
                    "show_close": true,
                    "show_maximize": true,
                    "show_minimize": true,
                    "allow_resize": true,
                    "close_hover_back_color": "#112233",
                    "close_hover_fore_color": "#445566",
                    "minimize_hover_back_color": "#778899",
                    "minimize_hover_fore_color": "#aabbcc",
                    "maximize_hover_back_color": "#ddeeff",
                    "maximize_hover_fore_color": "#010203"
                },
                "page": { "children": [] }
            }"##,
        )
        .expect("窗口悬停色布局");
        assert_eq!(
            layout.window.close_hover_back_color,
            Some(Color::rgb(0x11, 0x22, 0x33))
        );
        assert_eq!(
            layout.window.close_hover_fore_color,
            Some(Color::rgb(0x44, 0x55, 0x66))
        );
        assert_eq!(
            layout.window.minimize_hover_back_color,
            Some(Color::rgb(0x77, 0x88, 0x99))
        );
        assert_eq!(
            layout.window.minimize_hover_fore_color,
            Some(Color::rgb(0xaa, 0xbb, 0xcc))
        );
        assert_eq!(
            layout.window.maximize_hover_back_color,
            Some(Color::rgb(0xdd, 0xee, 0xff))
        );
        assert_eq!(
            layout.window.maximize_hover_fore_color,
            Some(Color::rgb(0x01, 0x02, 0x03))
        );

        // 指针停在关闭按钮上时，AppLayout 把 JSON 颜色写进标题栏。
        let mut view = View::new(400.0, 200.0);
        view.pointer(375.0, 18.0);
        layout.build(&mut view, &Theme::default(), &serde_json::json!({}), false);
        let document =
            view.build(|text, _slot, size| (text.chars().count() as f32 * size * 0.6, size * 1.25));
        assert!(document.elements.iter().any(|element| matches!(
            element,
            cloud_ui_render::Element::Rect { color, .. }
                if *color == Color::rgb(0x11, 0x22, 0x33)
        )));
        assert!(document.elements.iter().any(|element| matches!(
            element,
            cloud_ui_render::Element::Svg { source, .. } if source.contains("#445566")
        )));
    }

    #[test]
    fn panel_style_fields_parse_and_draw_border() {
        let mut layout = AppLayout::parse(
            r##"{
                "window": {
                    "title": "T",
                    "size": [320, 200],
                    "show_close": true,
                    "show_maximize": true,
                    "show_minimize": true,
                    "allow_resize": true
                },
                "page": {
                    "children": [
                        {
                            "type": "panel",
                            "background": "card",
                            "radius": 8,
                            "border_width": 2,
                            "border_color": "#11223344",
                            "children": []
                        }
                    ]
                }
            }"##,
        )
        .expect("panel style");

        let theme = Theme::default();
        let mut view = View::new(320.0, 200.0);
        layout.build(&mut view, &theme, &serde_json::json!({}), false);
        let document =
            view.build(|text, _slot, size| (text.chars().count() as f32 * size * 0.6, size * 1.25));

        assert!(any_element(&document.elements, &|element| matches!(
            element,
            cloud_ui_render::Element::Rect { color, radius, .. }
                if *color == theme.card && (*radius - 8.0).abs() < f32::EPSILON
        )));
        assert!(any_element(&document.elements, &|element| matches!(
            element,
            cloud_ui_render::Element::Path { color, .. }
                if *color == Color::rgba(0x22, 0x33, 0x44, 0x11)
        )));
    }

    #[test]
    fn panel_style_rejects_unknown_color_token() {
        let error = AppLayout::parse(
            r##"{
                "window": {
                    "title": "T",
                    "size": [320, 200],
                    "show_close": true,
                    "show_maximize": true,
                    "show_minimize": true,
                    "allow_resize": true
                },
                "page": {
                    "children": [
                        { "type": "panel", "border_color": "nope", "children": [] }
                    ]
                }
            }"##,
        )
        .expect_err("非法颜色 token");
        assert!(error.to_string().contains("panel.border_color"));
    }

    #[test]
    fn root_page_height_excludes_title_bar() {
        let mut layout = AppLayout::parse(
            r##"{
                "window": {
                    "title": "T",
                    "show_close": true,
                    "show_maximize": true,
                    "show_minimize": true,
                    "allow_resize": true
                },
                "page": {
                    "layout": { "direction": "row", "align": "stretch" },
                    "children": [
                        {
                            "type": "panel",
                            "grow": 1,
                            "padding": 0,
                            "background": "#FF112233",
                            "children": []
                        }
                    ]
                }
            }"##,
        )
        .expect("标题栏与根页面");
        let mut view = View::new(320.0, 200.0);
        layout.build(&mut view, &Theme::default(), &serde_json::json!({}), false);
        let document =
            view.build(|text, _slot, size| (text.chars().count() as f32 * size * 0.6, size * 1.25));
        assert!(document.elements.iter().any(|element| matches!(
            element,
            cloud_ui_render::Element::Rect { y, height, color, .. }
                if *color == Color::rgb(0x11, 0x22, 0x33)
                    && (*y - 36.0).abs() < 0.01
                    && (*height - 164.0).abs() < 0.01
        )));
    }

    #[test]
    fn window_background_override_parses_and_draws() {
        let mut layout = AppLayout::parse(
            r##"{
                "window": {
                    "title": "T",
                    "background": "#FFFFFFFF",
                    "show_close": true,
                    "show_maximize": true,
                    "show_minimize": true,
                    "allow_resize": true
                },
                "page": { "children": [] }
            }"##,
        )
        .expect("窗口背景色");
        assert_eq!(layout.window.background, Some(Color::rgb(255, 255, 255)));

        let mut view = View::new(320.0, 200.0);
        layout.build(&mut view, &Theme::default(), &serde_json::json!({}), false);
        let document =
            view.build(|text, _slot, size| (text.chars().count() as f32 * size * 0.6, size * 1.25));
        assert!(document.elements.iter().any(|element| matches!(
            element,
            cloud_ui_render::Element::Rect { color, .. }
                if *color == Color::rgb(255, 255, 255)
        )));
    }

    #[test]
    fn window_button_hover_colors_default_to_theme() {
        let layout = AppLayout::parse(
            r#"{
                "window": {
                    "title": "T",
                    "show_close": true,
                    "show_maximize": true,
                    "show_minimize": true,
                    "allow_resize": true
                },
                "page": { "children": [] }
            }"#,
        )
        .expect("窗口缺省悬停色");
        assert!(layout.window.close_hover_back_color.is_none());
        assert!(layout.window.close_hover_fore_color.is_none());
        assert!(layout.window.minimize_hover_back_color.is_none());
        assert!(layout.window.minimize_hover_fore_color.is_none());
        assert!(layout.window.maximize_hover_back_color.is_none());
        assert!(layout.window.maximize_hover_fore_color.is_none());
    }

    #[test]
    fn window_minimum_size_parses_and_defaults_to_initial_size() {
        let layout = AppLayout::parse(
            r#"{
                "window": {
                    "size": [960, 680],
                    "show_close": true,
                    "show_maximize": true,
                    "show_minimize": true,
                    "allow_resize": true,
                    "minimum_width": 540,
                    "minimum_height": 580
                },
                "page": { "children": [] }
            }"#,
        )
        .expect("窗口最小尺寸布局");
        let options = layout.window();
        assert_eq!(options.minimum_width, Some(540.0));
        assert_eq!(options.minimum_height, Some(580.0));
        assert_eq!(options.minimum_size(), (540.0, 580.0));
        assert_eq!(options.initial_size(), (960.0, 680.0));

        let layout = AppLayout::parse(
            r#"{
                "window": {
                    "size": [960, 680],
                    "show_close": true,
                    "show_maximize": true,
                    "show_minimize": true,
                    "allow_resize": true,
                    "minimum_width": null,
                    "minimum_height": null
                },
                "page": { "children": [] }
            }"#,
        )
        .expect("窗口最小尺寸为空");
        let options = layout.window();
        assert_eq!(options.minimum_width, None);
        assert_eq!(options.minimum_height, None);
        assert_eq!(options.minimum_size(), (960.0, 680.0));
    }

    #[test]
    fn window_minimum_size_must_be_positive() {
        let error = AppLayout::parse(
            r#"{
                "window": {
                    "show_close": true,
                    "show_maximize": true,
                    "show_minimize": true,
                    "allow_resize": true,
                    "minimum_width": 0
                },
                "page": { "children": [] }
            }"#,
        )
        .expect_err("最小宽度为 0");
        assert!(error.to_string().contains("window.minimum_width"));
    }

    #[test]
    fn window_buttons_and_resize_can_be_disabled() {
        let layout = AppLayout::parse(
            r#"{
                "window": {
                    "title": "T",
                    "show_close": false,
                    "show_maximize": false,
                    "show_minimize": false,
                    "allow_resize": false
                },
                "page": { "children": [] }
            }"#,
        )
        .expect("layout");
        let options = layout.window();
        assert!(!options.show_close);
        assert!(!options.show_maximize);
        assert!(!options.show_minimize);
        assert!(!options.allow_resize);
    }

    #[test]
    fn window_buttons_are_required() {
        let error = AppLayout::parse(
            r#"{
                "window": {
                    "title": "T",
                    "show_close": true,
                    "show_maximize": true,
                    "show_minimize": true
                },
                "page": { "children": [] }
            }"#,
        )
        .expect_err("allow_resize 必填");
        assert!(error.to_string().contains("window.allow_resize"));

        let error = AppLayout::parse(
            r#"{
                "window": {
                    "title": "T",
                    "show_maximize": true,
                    "show_minimize": true,
                    "allow_resize": true
                },
                "page": { "children": [] }
            }"#,
        )
        .expect_err("show_close 必填");
        assert!(error.to_string().contains("window.show_close"));
    }

    #[test]
    fn layout_size_attrs_drive_percent_and_grow() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": {
                    "scroll": false,
                    "layout": { "direction": "row", "gap": 10, "align": "stretch" },
                    "children": [
                        { "type": "panel", "width": "25%", "height": 50, "children": [] },
                        { "type": "panel", "width": "25%", "height": 50, "children": [] },
                        { "type": "panel", "grow": 1, "height": 50, "children": [] }
                    ]
                }
            }"#,
        )
        .expect("尺寸属性");
        let document = build_document(&mut layout, 400.0, 300.0);
        let mut rects = Vec::new();
        panel_rects(&document.elements, &mut rects, (400.0, 300.0));
        assert_eq!(rects.len(), 3, "应有三块面板");
        assert!((rects[0].2 - 100.0).abs() < 0.5, "25% 宽 = 100");
        assert!((rects[1].0 - 110.0).abs() < 0.5, "第二块 x = 100 + gap");
        assert!((rects[2].2 - 180.0).abs() < 0.5, "grow 吃掉剩余宽度");
    }

    #[test]
    fn layout_size_binding_resolves_to_points() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": {
                    "scroll": false,
                    "children": [{
                        "type": "panel",
                        "width": "{{w}}",
                        "height": "{{h}}",
                        "children": []
                    }]
                }
            }"#,
        )
        .expect("尺寸绑定");
        let mut view = View::new(400.0, 300.0);
        let theme = Theme::default();
        layout.build(
            &mut view,
            &theme,
            &serde_json::json!({ "w": 120, "h": 40 }),
            false,
        );
        let document =
            view.build(|text, _slot, size| (text.chars().count() as f32 * size * 0.6, size * 1.25));
        let mut rects = Vec::new();
        panel_rects(&document.elements, &mut rects, (400.0, 300.0));
        assert_eq!(rects.len(), 1);
        assert!((rects[0].2 - 120.0).abs() < 0.5);
        assert!((rects[0].3 - 40.0).abs() < 0.5);
    }

    #[test]
    fn breakpoints_switch_direction_by_window_width() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": {
                    "scroll": false,
                    "layout": {
                        "direction": "column",
                        "gap": 10,
                        "breakpoints": [{ "max_width": 320, "direction": "row" }]
                    },
                    "children": [
                        { "type": "panel", "width": 50, "height": 40, "children": [] },
                        { "type": "panel", "width": 50, "height": 40, "children": [] }
                    ]
                }
            }"#,
        )
        .expect("断点布局");

        let wide = build_document(&mut layout, 500.0, 300.0);
        let mut wide_rects = Vec::new();
        panel_rects(&wide.elements, &mut wide_rects, (500.0, 300.0));
        assert!(
            (wide_rects[0].0 - wide_rects[1].0).abs() < 0.5,
            "宽窗口纵向"
        );
        assert!(wide_rects[1].1 > wide_rects[0].1);

        let narrow = build_document(&mut layout, 300.0, 300.0);
        let mut narrow_rects = Vec::new();
        panel_rects(&narrow.elements, &mut narrow_rects, (300.0, 300.0));
        assert!(
            (narrow_rects[0].1 - narrow_rects[1].1).abs() < 0.5,
            "窄窗口横向"
        );
        assert!(narrow_rects[1].0 > narrow_rects[0].0);
    }

    #[test]
    fn responsive_layout_wraps_at_min_item_width() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": {
                    "scroll": false,
                    "layout": { "type": "responsive", "min_item_width": 150, "gap": 10 },
                    "children": [
                        { "type": "panel", "height": 40, "children": [] },
                        { "type": "panel", "height": 40, "children": [] },
                        { "type": "panel", "height": 40, "children": [] }
                    ]
                }
            }"#,
        )
        .expect("响应式布局");

        let wide = build_document(&mut layout, 600.0, 300.0);
        let mut wide_rects = Vec::new();
        panel_rects(&wide.elements, &mut wide_rects, (600.0, 300.0));
        assert!(
            (wide_rects[0].1 - wide_rects[2].1).abs() < 0.5,
            "宽窗口一行"
        );
        assert!((wide_rects[0].2 - 150.0).abs() < 0.5, "最小项宽生效");

        let narrow = build_document(&mut layout, 400.0, 300.0);
        let mut narrow_rects = Vec::new();
        panel_rects(&narrow.elements, &mut narrow_rects, (400.0, 300.0));
        assert!(narrow_rects[2].1 > narrow_rects[0].1, "窄窗口第三项换行");
    }

    #[test]
    fn grid_min_item_width_gives_uniform_columns() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": {
                    "scroll": false,
                    "layout": { "type": "grid", "min_item_width": 100, "gap": 10 },
                    "children": [
                        { "type": "panel", "width": "100%", "height": 30, "children": [] },
                        { "type": "panel", "width": "100%", "height": 30, "children": [] },
                        { "type": "panel", "width": "100%", "height": 30, "children": [] },
                        { "type": "panel", "width": "100%", "height": 30, "children": [] }
                    ]
                }
            }"#,
        )
        .expect("自动列网格");

        let document = build_document(&mut layout, 340.0, 200.0);
        let mut rects = Vec::new();
        panel_rects(&document.elements, &mut rects, (340.0, 200.0));
        assert_eq!(rects.len(), 4, "四块面板");
        // (340 + 10) / (100 + 10) = 3.18 → 3 列，列宽 (340 - 2 × 10) / 3。
        let column = (340.0 - 20.0) / 3.0;
        assert!((rects[0].2 - column).abs() < 0.5, "三列等宽");
        assert!(
            (rects[1].0 - rects[0].0 - column - 10.0).abs() < 0.5,
            "列间距 10"
        );
        assert!(rects[3].1 > rects[0].1, "第 4 项换到第二行");
    }

    #[test]
    fn labeled_check_truncates_inside_a_narrow_cell() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": {
                    "scroll": false,
                    "layout": { "type": "grid", "min_item_width": 120, "gap": 6 },
                    "children": [
                        {
                            "type": "check_box_with_label",
                            "name": "fuzzy-wang",
                            "text": "wang / huang",
                            "value": false
                        }
                    ]
                }
            }"#,
        )
        .expect("自动列");

        // 120 宽只有一列；复选框 18、间距 8，标签最多 94 宽（自然宽度 100.8）。
        let document = build_document(&mut layout, 120.0, 100.0);
        let block = document
            .elements
            .iter()
            .find_map(|element| match element {
                cloud_ui_render::Element::TextBlock(block) if block.text == "wang / huang" => {
                    Some(block)
                }
                _ => None,
            })
            .expect("标签应画成可截断的 TextBlock");
        assert!(block.ellipsis && block.max_lines == 1, "按单行省略号截断");
        assert!(
            (block.width - 94.0).abs() <= 0.5,
            "标签正好占单元格剩余宽度，实际 {}",
            block.width
        );
    }

    #[test]
    fn labeled_checks_in_a_wide_auto_grid_keep_full_text() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": {
                    "scroll": false,
                    "padding": 16,
                    "children": [{
                        "type": "panel",
                        "background": "card",
                        "padding": 16,
                        "children": [{
                            "type": "stem",
                            "layout": { "type": "grid", "min_item_width": 150, "gap": 6 },
                            "children": [
                                { "type": "check_box_with_label", "name": "a", "text": "zh / z", "value": false },
                                { "type": "check_box_with_label", "name": "b", "text": "ch / c", "value": false },
                                { "type": "check_box_with_label", "name": "c", "text": "sh / s", "value": false },
                                { "type": "check_box_with_label", "name": "d", "text": "r / l", "value": false },
                                { "type": "check_box_with_label", "name": "e", "text": "n / l", "value": false },
                                { "type": "check_box_with_label", "name": "f", "text": "f / h", "value": false },
                                { "type": "check_box_with_label", "name": "g", "text": "u / ü", "value": false },
                                { "type": "check_box_with_label", "name": "h", "text": "uo / o", "value": false },
                                { "type": "check_box_with_label", "name": "i", "text": "an / ang", "value": false },
                                { "type": "check_box_with_label", "name": "j", "text": "en / eng", "value": false },
                                { "type": "check_box_with_label", "name": "k", "text": "in / ing", "value": false },
                                { "type": "check_box_with_label", "name": "l", "text": "wang / huang", "value": false }
                            ]
                        }]
                    }]
                }
            }"#,
        )
        .expect("自动列");

        let document = build_document(&mut layout, 1020.0, 740.0);
        let blocks = document
            .elements
            .iter()
            .filter(|element| matches!(element, cloud_ui_render::Element::TextBlock(_)))
            .count();
        assert_eq!(blocks, 0, "列够宽时标签按普通文字画，不该出现省略号");
        assert!(document.elements.iter().any(|element| matches!(
            element,
            cloud_ui_render::Element::Text { text, .. } if text == "zh / z"
        )));
    }

    #[test]
    fn grid_breakpoint_changes_column_count() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": {
                    "scroll": false,
                    "layout": {
                        "type": "grid",
                        "columns": ["1fr", "1fr"],
                        "gap": 10,
                        "breakpoints": [{ "max_width": 300, "columns": ["1fr"] }]
                    },
                    "children": [
                        { "type": "panel", "height": 40, "children": [] },
                        { "type": "panel", "height": 40, "children": [] }
                    ]
                }
            }"#,
        )
        .expect("网格布局");

        let wide = build_document(&mut layout, 500.0, 300.0);
        let mut wide_rects = Vec::new();
        panel_rects(&wide.elements, &mut wide_rects, (500.0, 300.0));
        assert!(
            (wide_rects[0].1 - wide_rects[1].1).abs() < 0.5,
            "宽窗口两列"
        );
        assert!(wide_rects[1].0 > wide_rects[0].0);

        let narrow = build_document(&mut layout, 300.0, 300.0);
        let mut narrow_rects = Vec::new();
        panel_rects(&narrow.elements, &mut narrow_rects, (300.0, 300.0));
        assert!(narrow_rects[1].1 > narrow_rects[0].1, "窄窗口单列换行");
    }

    #[test]
    fn root_page_has_no_scroll_viewport() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": {
                    "children": [{
                        "type": "panel",
                        "width": "100%",
                        "height": 600,
                        "children": []
                    }]
                }
            }"#,
        )
        .expect("根页面");
        let mut view = View::new(400.0, 200.0);
        let theme = Theme::default();
        layout.build(&mut view, &theme, &serde_json::json!({}), false);
        let document =
            view.build(|text, _slot, size| (text.chars().count() as f32 * size * 0.6, size * 1.25));
        assert!(
            view.scrollable_page_metrics("$page").is_none(),
            "根页面不应有自动滚动视口"
        );
        assert!(
            !document
                .scroll_targets
                .iter()
                .any(|target| target.name == "$page"),
            "根页面不应登记滚轮滚动目标"
        );
    }

    #[test]
    fn root_page_never_scrolls_even_when_content_overflows() {
        for page in [
            r#"{ "page": { "children": [{ "type": "spacer", "height": 600 }] } }"#,
            r#"{ "page": { "scroll": false, "children": [{ "type": "spacer", "height": 600 }] } }"#,
            r#"{ "page": { "scroll": true, "children": [{ "type": "spacer", "height": 600 }] } }"#,
        ] {
            let mut layout = AppLayout::parse(page).expect("根页面");
            let document = build_document(&mut layout, 400.0, 200.0);
            assert!(
                !document
                    .scroll_targets
                    .iter()
                    .any(|target| target.name == "$page"),
                "根页面不应支持滚轮滚动，需要滚动时请放 scrollable_page"
            );
        }
    }

    #[test]
    fn button_slide_rail_json_parses_and_maps_regions() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": {
                    "scroll": false,
                    "children": [{
                        "type": "button_slide_rail",
                        "name": "nav",
                        "list": ["甲", "乙", "丙"],
                        "selected": 1,
                        "width": "100%",
                        "height": 40
                    }]
                }
            }"#,
        )
        .expect("按钮滑轨布局");
        assert_eq!(layout.state.rails["nav"].selected, 1);
        assert_eq!(layout.button_slide_rail_selected_index("nav"), Some(1));
        assert_eq!(
            layout.button_slide_rail_selected_item("nav").as_deref(),
            Some("乙")
        );
        assert_eq!(
            rail_action("nav.button_slide_rail.2", &layout.state.rails),
            Some(("nav".to_owned(), 2))
        );
        let document = build_document(&mut layout, 400.0, 300.0);
        assert!(
            document
                .regions
                .iter()
                .any(|region| region.name == "nav.button_slide_rail.0")
        );
        assert!(
            document
                .regions
                .iter()
                .any(|region| region.name == "nav.button_slide_rail.2")
        );
    }

    #[test]
    fn button_slide_rail_wheel_steps_selection_and_clamps() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": {
                    "scroll": false,
                    "children": [{
                        "type": "button_slide_rail",
                        "name": "nav",
                        "list": ["甲", "乙", "丙"],
                        "selected": 1
                    }]
                }
            }"#,
        )
        .expect("按钮滑轨布局");
        layout.wheel_button_slide_rail("nav", 1);
        assert_eq!(layout.button_slide_rail_selected_index("nav"), Some(2));
        assert!(matches!(
            layout.take_events().as_slice(),
            [LayoutEvent::ButtonSlideRailSelectedIndexChanged {
                name,
                selected_index,
            }] if name == "nav" && *selected_index == 2
        ));

        // 已经在最后一项：滚轮继续向下不改变、不派发事件。
        layout.wheel_button_slide_rail("nav", 1);
        assert_eq!(layout.button_slide_rail_selected_index("nav"), Some(2));
        assert!(layout.take_events().is_empty());

        layout.wheel_button_slide_rail("nav", -1);
        assert_eq!(layout.button_slide_rail_selected_index("nav"), Some(1));
        assert_eq!(
            layout.button_slide_rail_selected_item("nav").as_deref(),
            Some("乙")
        );
        assert_eq!(layout.take_events().len(), 1);

        // 第一项再向上同样夹住。
        layout.wheel_button_slide_rail("nav", -1);
        assert_eq!(layout.button_slide_rail_selected_index("nav"), Some(0));
        assert_eq!(layout.take_events().len(), 1);
        layout.wheel_button_slide_rail("nav", -1);
        assert_eq!(layout.button_slide_rail_selected_index("nav"), Some(0));
        assert!(layout.take_events().is_empty());
    }

    #[test]
    fn button_slide_rail_json_applies_color_attributes() {
        let mut layout = AppLayout::parse(
            r##"{
                "page": {
                    "scroll": false,
                    "children": [{
                        "type": "button_slide_rail",
                        "name": "nav",
                        "list": ["甲", "乙"],
                        "selected": 0,
                        "border_color": "#112233",
                        "back_color": "#445566",
                        "slider_color": "#778899",
                        "selected_item_color": "#aabbcc",
                        "normal_item_color": "#ddeeff",
                        "text_size": 11
                    }]
                }
            }"##,
        )
        .expect("按钮滑轨颜色布局");
        let document = build_document(&mut layout, 400.0, 200.0);
        let colors: Vec<Color> = document
            .elements
            .iter()
            .filter_map(|element| match element {
                cloud_ui_render::Element::Rect { color, .. } => Some(*color),
                _ => None,
            })
            .collect();
        for color in [
            Color::rgb(0x11, 0x22, 0x33),
            Color::rgb(0x44, 0x55, 0x66),
            Color::rgb(0x77, 0x88, 0x99),
        ] {
            assert!(colors.contains(&color), "缺少颜色 {color:?}");
        }
        let text_color = |needle: &str| {
            document
                .elements
                .iter()
                .find_map(|element| match element {
                    cloud_ui_render::Element::Text { text, color, .. } if text == needle => {
                        Some(*color)
                    }
                    _ => None,
                })
                .unwrap()
        };
        assert_eq!(text_color("甲"), Color::rgb(0xaa, 0xbb, 0xcc));
        assert_eq!(text_color("乙"), Color::rgb(0xdd, 0xee, 0xff));
        let text_size = |needle: &str| {
            document
                .elements
                .iter()
                .find_map(|element| match element {
                    cloud_ui_render::Element::Text { text, size, .. } if text == needle => {
                        Some(*size)
                    }
                    _ => None,
                })
                .unwrap()
        };
        assert_eq!(text_size("甲"), 11.0);
        assert_eq!(text_size("乙"), 11.0);
    }

    #[test]
    fn button_slide_rail_slider_defaults_to_border_color() {
        let mut layout = AppLayout::parse(
            r##"{
                "page": {
                    "scroll": false,
                    "children": [{
                        "type": "button_slide_rail",
                        "name": "nav",
                        "list": ["甲", "乙"],
                        "border_color": "#112233"
                    }]
                }
            }"##,
        )
        .expect("按钮滑轨默认滑块颜色");
        let document = build_document(&mut layout, 400.0, 200.0);
        let border = Color::rgb(0x11, 0x22, 0x33);
        let count = document
            .elements
            .iter()
            .filter(|element| {
                matches!(element, cloud_ui_render::Element::Rect { color, .. } if *color == border)
            })
            .count();
        // 外框一次 + 滑块缺省跟随边框颜色一次。
        assert_eq!(count, 2);
    }

    #[test]
    fn resolves_nested_data() {
        let data = serde_json::json!({ "user": { "name": "Ada" }, "n": 3 });
        assert_eq!(resolve("{{ user.name }} / {{n}}", &data), "Ada / 3");
        assert_eq!(resolve("{{missing}}", &data), "");
        assert_eq!(resolve("plain", &data), "plain");
    }

    #[test]
    fn rejects_unknown_nodes() {
        let error = AppLayout::parse(
            r#"{
                "page": { "children": [{ "type": "chart" }] }
            }"#,
        )
        .expect_err("unknown node");
        assert!(error.to_string().contains("不支持的节点类型"));
    }

    #[test]
    fn parses_and_builds_composite_nodes() {
        let mut layout = AppLayout::parse(
            r##"{
                "version": 2,
                "page": {
                    "children": [
                        {
                            "type": "list_box",
                            "name": "recent",
                            "height": 80,
                            "selected": 0,
                            "items": [
                                "甲",
                                { "title": "乙", "detail": "说明", "action": "row-b" }
                            ]
                        },
                        {
                            "type": "scrollable_page",
                            "name": "page",
                            "height": 80,
                            "children": [{ "type": "label", "text": "页内" }]
                        },
                        {
                            "type": "combo_box",
                            "name": "combo",
                            "items": ["一", "二"],
                            "selected": 1,
                            "width": 160
                        },
                        {
                            "type": "calendar_box",
                            "name": "date",
                            "selected": "2026-11-15",
                            "width": 160
                        },
                        {
                            "type": "table",
                            "columns": [80, "1fr"],
                            "header": ["名称", "说明"],
                            "rows": [
                                ["甲", "第一行"],
                                [{ "text": "跨两列", "span": 2 }]
                            ]
                        },
                        { "type": "text_block", "text": "自动换行测试", "max_lines": 2 },
                        { "type": "text_edit", "name": "num", "text": "42", "text_type": 1 }
                    ]
                }
            }"##,
        )
        .expect("composite layout");

        assert_eq!(
            layout.state.lists["recent"].selected,
            vec![0],
            "JSON 的初始选中要进跨帧状态"
        );
        for action in ["recent#0", "row-b"] {
            assert!(
                layout.state.actions.contains_key(action),
                "列表行动作 {action} 应登记到动作表"
            );
        }

        let theme = Theme::default();
        let data = serde_json::json!({});
        let mut view = View::new(400.0, 600.0);
        layout.build(&mut view, &theme, &data, false);
        let document =
            view.build(|text, _slot, size| (text.chars().count() as f32 * size * 0.6, size * 1.25));

        assert!(document.regions.iter().any(|region| region.name == "combo"));
        assert!(document.regions.iter().any(|region| region.name == "date"));
        assert!(any_element(&document.elements, &|element| matches!(
            element,
            cloud_ui_render::Element::ListBox(list) if list.region_name == "recent"
        )));
        let metrics = view
            .scrollable_page_metrics("page")
            .expect("可滚动页面应记录 metrics");
        assert!(metrics.viewport_height > 0.0);
        assert_eq!(layout.list_selected("recent"), Some(0));
        assert_eq!(layout.combo_selected("combo"), Some(1));
        assert_eq!(layout.combo_text("combo").as_deref(), Some("二"));
        assert_eq!(
            layout.calendar_selected("date"),
            CalendarDate::new(2026, 11, 15)
        );
        assert!(layout.set_combo_selected("combo", Some(0)));
        assert_eq!(layout.combo_selected("combo"), Some(0));
        assert!(layout.set_calendar_selected("date", CalendarDate::new(2026, 12, 1)));
        assert_eq!(
            layout.calendar_selected("date"),
            CalendarDate::new(2026, 12, 1)
        );
        assert!(!layout.set_combo_selected("missing", Some(0)));
        assert!(!layout.set_calendar_selected("missing", None));
    }

    #[test]
    fn parses_data_bound_controls_and_custom_nodes() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "flex_spacer" },
                    {
                        "type": "radio_button", "name": "r0", "group": "g", "index": 0,
                        "value": "{{r0}}"
                    },
                    { "type": "check_box", "name": "c0", "value": "{{c0}}" },
                    { "type": "switch", "name": "s0", "value": "{{s0}}" },
                    {
                        "type": "numeric_slide_rail", "name": "slide",
                        "width": 160, "minimum": 0, "maximum": 100,
                        "value": "{{slide_value}}"
                    },
                    {
                        "type": "drop_down_button", "name": "dd", "text": "{{dd_text}}",
                        "width": 180, "expanded": "{{dd_open}}"
                    },
                    { "type": "text_box", "name": "box", "height": 80, "auto_wrap": "{{wrap}}" },
                    { "type": "custom", "name": "canvas" }
                ] }
            }"#,
        )
        .expect("bound controls");
        layout.register_custom("canvas", |ui, theme, _data, _name| {
            ui.label("自定义画布", theme.label())
        });

        let theme = Theme::default();
        let data = serde_json::json!({
            "r0": true, "c0": false, "s0": true, "slide_value": 42,
            "dd_text": "打开", "dd_open": false, "wrap": true
        });
        let mut view = View::new(400.0, 400.0);
        layout.build(&mut view, &theme, &data, false);
        let document =
            view.build(|text, _slot, size| (text.chars().count() as f32 * size * 0.6, size * 1.25));
        assert!(any_element(&document.elements, &|element| matches!(
            element,
            cloud_ui_render::Element::Text { text, .. } if text == "自定义画布"
        )));
    }

    #[test]
    fn validates_binding_paths_and_types() {
        let layout = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "label", "text": "你好，{{user.name}}" },
                    { "type": "check_box", "name": "on", "value": "{{enabled}}" }
                ] }
            }"#,
        )
        .expect("binding layout");

        let errors = layout
            .validate_data(&serde_json::json!({}))
            .expect_err("缺失绑定应报错");
        assert_eq!(errors.len(), 2, "每个路径应各报一次");
        assert!(errors.iter().any(|error| error.path == "user.name"));
        assert!(errors.iter().any(|error| error.path == "enabled"));

        let errors = layout
            .validate_data(&serde_json::json!({
                "user": { "name": 3 },
                "enabled": "true"
            }))
            .expect_err("类型不匹配应报错");
        assert_eq!(errors.len(), 2);

        layout
            .validate_data(&serde_json::json!({
                "user": { "name": "Ada" },
                "enabled": true
            }))
            .expect("类型匹配");
    }

    #[test]
    fn rejects_unknown_fields_and_duplicate_stateful_names() {
        let error = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "label", "text": "x", "colour": "red" }
                ] }
            }"#,
        )
        .expect_err("未知字段");
        assert!(error.to_string().contains("不支持字段 colour"));

        let error = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "list_box", "name": "same", "items": [] },
                    { "type": "list_box", "name": "same", "items": [] }
                ] }
            }"#,
        )
        .expect_err("重名");
        assert!(error.to_string().contains("控件名 same 重复"));

        let error = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "radio_button", "name": "a", "group": "g", "index": 0 },
                    { "type": "radio_button", "name": "b", "group": "g", "index": 0 }
                ] }
            }"#,
        )
        .expect_err("单选按钮组重复");
        assert!(error.to_string().contains("group `g` / index 0 重复"));
    }

    #[test]
    fn list_selection_can_be_set() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "list_box", "name": "recent", "selected": 0,
                      "items": ["甲", "乙"] }
                ] }
            }"#,
        )
        .expect("list layout");
        assert_eq!(layout.list_selected("recent"), Some(0));
        assert!(layout.set_list_selected("recent", Some(1)));
        assert_eq!(layout.list_selected("recent"), Some(1));
        assert!(!layout.set_list_selected("missing", Some(0)));
    }

    #[test]
    fn list_box_multiple_selection_parses_and_toggles() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "list_box", "name": "recent", "multiple": true,
                      "selected": [2, 0, 2], "items": ["甲", "乙", "丙"] }
                ] }
            }"#,
        )
        .expect("multiple list");
        assert!(layout.state.lists["recent"].multiple);
        assert_eq!(layout.list_selected_indices("recent"), Some(&[0, 2][..]));
        assert_eq!(layout.list_selected("recent"), Some(0));

        assert!(layout.set_list_selected_indices("recent", &[3, 1, 3]));
        assert_eq!(layout.list_selected_indices("recent"), Some(&[1, 3][..]));

        let mut list = ListBoxState {
            multiple: true,
            selected: vec![1],
            ..ListBoxState::default()
        };
        let mut events = Vec::new();
        apply_list_click(&mut list, "recent", 2, &mut events);
        assert_eq!(list.selected, vec![1, 2]);
        assert!(matches!(
            events.as_slice(),
            [LayoutEvent::ListSelectionChanged { name, selected }]
                if name == "recent" && selected == &[1, 2]
        ));

        apply_list_click(&mut list, "recent", 1, &mut events);
        assert_eq!(list.selected, vec![2]);
        assert!(matches!(
            events.last(),
            Some(LayoutEvent::ListSelectionChanged { name, selected })
                if name == "recent" && selected == &[2]
        ));
    }

    #[test]
    fn list_box_single_selection_replaces_and_keeps_event() {
        let mut list = ListBoxState::default();
        let mut events = Vec::new();
        apply_list_click(&mut list, "recent", 2, &mut events);
        apply_list_click(&mut list, "recent", 1, &mut events);
        assert_eq!(list.selected, vec![1]);
        assert_eq!(
            events,
            [
                LayoutEvent::ListSelected {
                    name: "recent".to_owned(),
                    index: 2,
                },
                LayoutEvent::ListSelected {
                    name: "recent".to_owned(),
                    index: 1,
                },
            ]
        );
    }

    #[test]
    fn list_box_selected_array_requires_multiple_mode() {
        let error = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "list_box", "name": "recent",
                      "selected": [0, 1], "items": ["甲", "乙"] }
                ] }
            }"#,
        )
        .expect_err("单选模式不允许两个下标");
        assert!(error.to_string().contains("multiple: true"), "{error}");
    }

    #[test]
    fn calendar_month_mode_defaults_false_and_can_be_set_in_json() {
        let layout = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "calendar_box", "name": "plain" },
                    { "type": "calendar_box", "name": "months", "month_mode": true }
                ] }
            }"#,
        )
        .expect("calendar layout");
        let Node::Stack { children, .. } = &layout.page.node else {
            panic!("根应是 stack");
        };
        let Node::CalendarBox {
            month_mode: plain, ..
        } = &children[0].node
        else {
            panic!("第一个节点应是 calendar_box");
        };
        let Node::CalendarBox {
            month_mode: months, ..
        } = &children[1].node
        else {
            panic!("第二个节点应是 calendar_box");
        };
        assert!(!plain);
        assert!(months);
    }

    #[test]
    fn calendar_today_is_read_only() {
        let error = AppLayout::parse(
            r#"{
                "page": { "children": [{
                    "type": "calendar_box",
                    "name": "date",
                    "today": "2026-11-30"
                }] }
            }"#,
        )
        .expect_err("today 不允许配置");
        assert!(error.to_string().contains("today"), "{error}");
    }

    #[test]
    fn parses_table_column_tracks() {
        let layout = AppLayout::parse(
            r#"{
                "page": { "children": [{
                    "type": "table",
                    "columns": [100, "1fr", "50%", "auto"],
                    "rows": []
                }] }
            }"#,
        )
        .expect("table layout");
        let Node::Stack { children, .. } = &layout.page.node else {
            panic!("根应是 stack");
        };
        let Node::Table(table) = &children[0].node else {
            panic!("第一个节点应是表格");
        };
        assert_eq!(
            table.columns,
            [
                GridTrack::Fixed(100.0),
                GridTrack::Fraction(1.0),
                GridTrack::Percent(0.5),
                GridTrack::Auto,
            ]
        );
    }

    #[test]
    fn rejects_bad_composite_fields() {
        let error = AppLayout::parse(
            r#"{
                "page": { "children": [{
                    "type": "calendar_box",
                    "name": "date",
                    "selected": "2026-13-01"
                }] }
            }"#,
        )
        .expect_err("bad date");
        assert!(error.to_string().contains("不是合法日期"));

        let error = AppLayout::parse(
            r#"{
                "page": { "children": [{
                    "type": "table",
                    "columns": ["12em"],
                    "rows": []
                }] }
            }"#,
        )
        .expect_err("bad track");
        assert!(error.to_string().contains("不是合法列宽"));
    }

    const PANEL_MAIN: &str = r##"{
        "version": 2,
        "window": {
            "title": "主窗口",
            "size": [640, 480],
            "show_close": true,
            "show_maximize": true,
            "show_minimize": true,
            "allow_resize": true
        },
        "page": {
            "layout": { "direction": "column", "gap": 8 },
            "children": [
                { "type": "text_button", "name": "outer", "text": "外层" },
                {
                    "type": "active_panel",
                    "name": "settings",
                    "src": "settings.json",
                    "x": 40,
                    "y": 60,
                    "width": 320,
                    "height": 240,
                    "min_width": 160,
                    "min_height": 80,
                    "max_width": 400,
                    "max_height": 300
                }
            ]
        }
    }"##;

    const PANEL_SUB: &str = r##"{
        "version": 2,
        "window": {
            "title": "设置",
            "show_close": true,
            "show_maximize": true,
            "show_minimize": true,
            "allow_resize": true
        },
        "page": {
            "layout": { "direction": "column", "gap": 6 },
            "children": [
                { "type": "text_button", "name": "apply", "text": "应用" },
                {
                    "type": "list_box",
                    "name": "items",
                    "items": ["甲", "乙"],
                    "selected": 1
                },
                { "type": "label", "text": "{{sub.title}}" }
            ]
        }
    }"##;

    fn panel_layout() -> AppLayout {
        AppLayout::parse_with_sources(PANEL_MAIN, &[("settings.json", PANEL_SUB)])
            .expect("active_panel 布局")
    }

    fn panel_view(layout: &mut AppLayout, data: &Value) -> cloud_ui_render::Document {
        let mut view = View::new(640.0, 480.0);
        layout.build(&mut view, &Theme::default(), data, false);
        view.build(|text, _slot, size| (text.chars().count() as f32 * size * 0.6, size * 1.25))
    }

    fn any_element(
        elements: &[cloud_ui_render::Element],
        predicate: &dyn Fn(&cloud_ui_render::Element) -> bool,
    ) -> bool {
        elements.iter().any(|element| {
            predicate(element)
                || match element {
                    cloud_ui_render::Element::SelfDrawingPanel(panel) => {
                        any_element(&panel.children, predicate)
                            || any_element(&panel.draw, predicate)
                    }
                    _ => false,
                }
        })
    }

    fn panel_rects(
        elements: &[cloud_ui_render::Element],
        out: &mut Vec<(f32, f32, f32, f32)>,
        viewport: (f32, f32),
    ) {
        for element in elements {
            match element {
                cloud_ui_render::Element::Rect {
                    x,
                    y,
                    width,
                    height,
                    radius,
                    ..
                } if *radius > 0.0
                    && !(*width >= viewport.0 - 0.5 && *height >= viewport.1 - 0.5) =>
                {
                    out.push((*x, *y, *width, *height));
                }
                cloud_ui_render::Element::SelfDrawingPanel(panel) => {
                    panel_rects(&panel.children, out, viewport);
                    panel_rects(&panel.draw, out, viewport);
                }
                _ => {}
            }
        }
    }

    fn build_document(
        layout: &mut AppLayout,
        width: f32,
        height: f32,
    ) -> cloud_ui_render::Document {
        build_document_with_data(layout, &serde_json::json!({}), width, height)
    }

    fn build_document_with_data(
        layout: &mut AppLayout,
        data: &serde_json::Value,
        width: f32,
        height: f32,
    ) -> cloud_ui_render::Document {
        let mut view = View::new(width, height);
        let theme = Theme::default();
        layout.build(&mut view, &theme, data, false);
        view.build(|text, _slot, size| (text.chars().count() as f32 * size * 0.6, size * 1.25))
    }

    fn contains_text(elements: &[cloud_ui_render::Element], needle: &str) -> bool {
        elements.iter().any(|element| match element {
            cloud_ui_render::Element::Text { text, .. } => text == needle,
            cloud_ui_render::Element::SelfDrawingPanel(panel) => {
                contains_text(&panel.children, needle) || contains_text(&panel.draw, needle)
            }
            _ => false,
        })
    }

    fn has_panel_at(elements: &[cloud_ui_render::Element], rect: (f32, f32, f32, f32)) -> bool {
        elements.iter().any(|element| match element {
            cloud_ui_render::Element::SelfDrawingPanel(panel) => {
                (panel.x, panel.y, panel.width, panel.height) == rect
                    || has_panel_at(&panel.children, rect)
            }
            _ => false,
        })
    }

    #[test]
    fn active_panel_requires_a_source_root() {
        let error = AppLayout::parse(PANEL_MAIN).expect_err("parse 不能加载子页面");
        assert!(error.to_string().contains("AppLayout::load"), "{error}");
    }

    #[test]
    fn active_panel_loads_subpage_with_prefixed_names() {
        let mut layout = panel_layout();
        let panel = &layout.state.panels["settings"];
        assert_eq!(
            panel.fallback_title, "设置",
            "title 省略时退回子页面窗口标题"
        );
        assert_eq!(panel.rect, Rect::new(40.0, 60.0, 320.0, 240.0));
        assert_eq!(layout.active_panel_collapsed("settings"), Some(false));

        let sub = layout.subpage("settings").expect("子页面实例");
        assert_eq!(sub.prefix, "settings/");
        assert_eq!(
            sub.list_selected("items"),
            Some(1),
            "子页面 API 接受本地名字"
        );

        let data = serde_json::json!({ "sub": { "title": "子" } });
        layout
            .validate_data(&data)
            .expect("父布局应一并校验子页面绑定");
        let document = panel_view(&mut layout, &data);

        let names: Vec<&str> = document
            .regions
            .iter()
            .map(|region| region.name.as_str())
            .collect();
        let surface = names
            .iter()
            .position(|name| *name == "settings/__surface")
            .expect("面板表面要挡住下层控件");
        let apply = names
            .iter()
            .position(|name| *name == "settings/apply")
            .expect("子页面控件名要带前缀");
        assert!(surface < apply, "子页面控件应排在面板表面之后");
        assert!(names.contains(&"outer"), "普通页面内容照常构建");

        let Some(cloud_ui_render::Region { shape, .. }) = document
            .regions
            .iter()
            .find(|region| region.name == "settings/__surface")
        else {
            panic!("缺面板表面区域");
        };
        let cloud_ui_render::HitShape::Rect(rect) = shape else {
            panic!("面板表面应是矩形");
        };
        assert_eq!(
            (rect.x, rect.y, rect.width, rect.height),
            (40.0, 60.0, 320.0, 240.0),
            "表面应铺满面板"
        );
    }

    #[test]
    fn active_panel_validation_reaches_subpage_bindings() {
        let layout = panel_layout();
        let errors = layout
            .validate_data(&serde_json::json!({}))
            .expect_err("缺 sub.title");
        assert!(
            errors[0].location.contains("子页面 settings"),
            "{:?}",
            errors[0]
        );
    }

    #[test]
    fn active_panel_rejects_bad_contracts() {
        let error = AppLayout::parse_with_sources(
            r#"{
                "page": { "children": [{
                    "type": "active_panel",
                    "name": "p",
                    "src": "missing.json"
                }] }
            }"#,
            &[],
        )
        .expect_err("缺子页面");
        assert!(error.to_string().contains("missing.json"), "{error}");

        let error = AppLayout::parse_with_sources(
            r#"{
                "page": { "children": [{
                    "type": "active_panel",
                    "name": "p",
                    "src": "sub.json",
                    "min_width": 300,
                    "max_width": 200
                }] }
            }"#,
            &[("sub.json", r#"{ "page": { "children": [] } }"#)],
        )
        .expect_err("min > max");
        assert!(error.to_string().contains("min_width"), "{error}");

        let error = AppLayout::parse_with_sources(
            r#"{
                "page": { "children": [{
                    "type": "panel",
                    "children": [{
                        "type": "active_panel",
                        "name": "p",
                        "src": "sub.json"
                    }]
                }] }
            }"#,
            &[("sub.json", r#"{ "page": { "children": [] } }"#)],
        )
        .expect_err("不在页面根直接子节点");
        assert!(
            error.to_string().contains("直接放在页面根节点下"),
            "{error}"
        );

        let error = AppLayout::parse_with_sources(
            r#"{
                "page": { "children": [{
                    "type": "panel",
                    "children": [{
                        "type": "active_panel",
                        "name": "p",
                        "src": "sub.json"
                    }]
                }] }
            }"#,
            &[("sub.json", r#"{ "page": { "children": [] } }"#)],
        )
        .expect_err("不在页面根直接子节点");
        assert!(
            error.to_string().contains("直接放在页面根节点下"),
            "{error}"
        );
    }

    #[test]
    fn nested_active_panels_render_inside_the_parent_content() {
        let main = r##"{
            "page": { "children": [{
                "type": "active_panel",
                "name": "settings",
                "src": "settings.json",
                "x": 40,
                "y": 60,
                "width": 400,
                "height": 320
            }] }
        }"##;
        let settings = r##"{
            "page": { "layout": { "direction": "column", "padding": 10 }, "children": [
                { "type": "label", "text": "父页面" },
                {
                    "type": "active_panel",
                    "name": "inner",
                    "src": "inner.json",
                    "x": 20,
                    "y": 30,
                    "width": 220,
                    "height": 160
                }
            ] }
        }"##;
        let inner = r##"{
            "page": { "children": [
                { "type": "text_button", "name": "apply", "text": "内层" }
            ] }
        }"##;
        let mut layout = AppLayout::parse_with_sources(
            main,
            &[("settings.json", settings), ("inner.json", inner)],
        )
        .expect("嵌套面板");

        let sub = layout.subpage("settings").expect("子页面");
        assert_eq!(
            sub.active_panel_rect("inner"),
            Some((20.0, 30.0, 220.0, 160.0))
        );
        assert!(sub.subpage("inner").is_some());

        layout.host_size = (800.0, 600.0);
        let document = panel_view(&mut layout, &serde_json::json!({}));
        for name in [
            "settings/__surface",
            "settings/inner/__surface",
            "settings/inner/apply",
        ] {
            assert!(
                document.regions.iter().any(|region| region.name == name),
                "{name} 应登记命中区域"
            );
        }
        // 内层面板落在父面板内容区里；元素坐标相对父面板的滚动客户区。
        assert!(
            has_panel_at(&document.elements, (20.0, 30.0, 220.0, 160.0)),
            "内层面板应画在父面板内容区里"
        );
    }

    #[test]
    fn active_panel_drag_resize_and_collapse() {
        let mut layout = panel_layout();
        layout.host_size = (640.0, 480.0);

        // 标题栏拖动。
        layout.start_panel_press(100.0, 70.0);
        layout.move_panel(140.0, 100.0);
        layout.finish_panel_press();
        assert_eq!(
            layout.active_panel_rect("settings"),
            Some((80.0, 90.0, 320.0, 240.0))
        );
        let events = layout.take_events();
        assert!(matches!(
            events.as_slice(),
            [LayoutEvent::ActivePanelChanged {
                width: 320.0,
                height: 240.0,
                collapsed: false,
                ..
            }]
        ));

        // 右下角缩放。
        layout.start_panel_press(398.0, 328.0);
        layout.move_panel(418.0, 338.0);
        layout.finish_panel_press();
        assert_eq!(
            layout.active_panel_rect("settings"),
            Some((80.0, 90.0, 340.0, 250.0))
        );

        // 收缩为胶囊，再点开恢复宽高。
        layout.start_panel_press(80.0 + 340.0 - 20.0, 90.0 + 16.0);
        layout.finish_panel_press();
        assert_eq!(layout.active_panel_collapsed("settings"), Some(true));
        assert_eq!(
            layout.active_panel_rect("settings"),
            Some((80.0, 90.0, COLLAPSED_WIDTH, COLLAPSED_HEIGHT))
        );
        layout.start_panel_press(80.0 + COLLAPSED_WIDTH * 0.5, 90.0 + COLLAPSED_HEIGHT * 0.5);
        layout.finish_panel_press();
        assert_eq!(layout.active_panel_collapsed("settings"), Some(false));
        assert_eq!(
            layout.active_panel_rect("settings"),
            Some((80.0, 90.0, 340.0, 250.0))
        );
    }

    #[test]
    fn active_panels_clamp_to_host_and_raise_on_press() {
        let mut layout = AppLayout::parse_with_sources(
            r#"{
                "page": { "children": [
                    { "type": "active_panel", "name": "a", "src": "sub.json",
                      "x": 10, "y": 10, "width": 300, "height": 200 },
                    { "type": "active_panel", "name": "b", "src": "sub.json",
                      "x": 60, "y": 60, "width": 300, "height": 200 }
                ] }
            }"#,
            &[("sub.json", r#"{ "page": { "children": [] } }"#)],
        )
        .expect("两个面板");

        layout.host_size = (640.0, 480.0);
        assert_eq!(layout.state.panel_order, ["a", "b"]);
        // 30,30 只落在 a 里，按下后 a 应移到末尾置顶。
        layout.start_panel_press(30.0, 30.0);
        assert_eq!(layout.state.panel_order, ["b", "a"]);
        layout.finish_panel_press();

        layout.host_size = (200.0, 150.0);
        layout.clamp_all_panels();
        assert_eq!(
            layout.active_panel_rect("a"),
            Some((0.0, 0.0, 200.0, 150.0))
        );
    }

    #[test]
    fn active_panel_programmatic_api_keeps_expanded_size() {
        let mut layout = panel_layout();
        layout.host_size = (640.0, 480.0);
        assert!(layout.set_active_panel_collapsed("settings", true));
        assert!(layout.set_active_panel_rect("settings", (100.0, 120.0, 400.0, 300.0)));
        assert_eq!(
            layout.active_panel_rect("settings"),
            Some((100.0, 120.0, COLLAPSED_WIDTH, COLLAPSED_HEIGHT))
        );
        assert!(layout.set_active_panel_collapsed("settings", false));
        assert_eq!(
            layout.active_panel_rect("settings"),
            Some((100.0, 120.0, 400.0, 300.0))
        );
        assert_eq!(layout.active_panel_rect("missing"), None);
        assert!(!layout.set_active_panel_collapsed("missing", true));
    }

    #[test]
    fn active_panel_events_and_popups_recurse() {
        let mut layout = panel_layout();
        layout
            .state
            .panels
            .get_mut("settings")
            .expect("面板")
            .layout
            .state
            .events
            .push(LayoutEvent::ListSelected {
                name: "settings/items".to_owned(),
                index: 0,
            });
        let events = layout.take_events();
        assert!(matches!(
            events.as_slice(),
            [LayoutEvent::ListSelected { name, index: 0 }] if name == "settings/items"
        ));
    }

    #[test]
    fn active_panel_title_supports_binding() {
        let main = r##"{
            "page": { "children": [{
                "type": "active_panel",
                "name": "settings",
                "title": "{{panel_title}}",
                "src": "sub.json"
            }] }
        }"##;
        let sub = r#"{ "page": { "children": [] } }"#;
        let mut layout =
            AppLayout::parse_with_sources(main, &[("sub.json", sub)]).expect("标题绑定布局");
        let errors = layout
            .validate_data(&serde_json::json!({}))
            .expect_err("缺 panel_title");
        assert!(
            errors[0].location.contains("active_panel settings"),
            "{errors:?}"
        );
        layout
            .validate_data(&serde_json::json!({ "panel_title": "动态标题" }))
            .expect("类型匹配");
        let document = panel_view(
            &mut layout,
            &serde_json::json!({ "panel_title": "动态标题" }),
        );
        assert!(contains_text(&document.elements, "动态标题"));
    }

    #[test]
    fn active_panel_can_be_added_and_removed_at_runtime() {
        let mut layout = panel_layout();
        assert!(layout.remove_active_panel("settings"));
        assert!(!layout.remove_active_panel("settings"));
        assert_eq!(layout.active_panel_rect("settings"), None);

        let mut options = ActivePanelOptions::new("settings", "settings.json");
        options.x = 10.0;
        options.y = 20.0;
        options.width = 300.0;
        options.height = 200.0;
        layout.add_active_panel(options.clone()).expect("重新添加");
        assert_eq!(
            layout.active_panel_rect("settings"),
            Some((10.0, 20.0, 300.0, 200.0))
        );
        let error = layout.add_active_panel(options).expect_err("重名应报错");
        assert!(error.to_string().contains("已存在"), "{error}");
    }

    #[test]
    fn active_panel_content_scrolls_when_taller_than_the_panel() {
        let main = r##"{
            "page": { "children": [{
                "type": "active_panel",
                "name": "settings",
                "src": "sub.json",
                "x": 40,
                "y": 60,
                "width": 320,
                "height": 140
            }] }
        }"##;
        let mut rows = String::new();
        for index in 0..30 {
            rows.push_str(&format!(
                r#"{{ "type": "label", "text": "第 {index} 行" }},"#
            ));
        }
        let sub = format!(
            r#"{{ "page": {{ "layout": {{ "direction": "column", "gap": 8, "padding": 14 }}, "children": [{}] }} }}"#,
            rows.trim_end_matches(',')
        );
        let mut layout =
            AppLayout::parse_with_sources(main, &[("sub.json", sub.as_str())]).expect("长内容面板");
        layout.host_size = (640.0, 480.0);
        let document = panel_view(&mut layout, &serde_json::json!({}));
        let target = document
            .scroll_targets
            .iter()
            .find(|target| target.name == "settings/__content")
            .expect("面板内容应登记滚动目标");
        assert!(target.max > 0.0, "内容高于面板时应可滚动");
    }

    #[test]
    fn dragging_snaps_to_window_edges() {
        let mut layout = panel_layout();
        layout.host_size = (640.0, 480.0);
        // 右边缘离窗口右侧 10 点，应吸附到 x = 640 - 320。
        layout.start_panel_press(100.0, 70.0);
        layout.move_panel(370.0, 70.0);
        layout.finish_panel_press();
        assert_eq!(
            layout.active_panel_rect("settings"),
            Some((320.0, 60.0, 320.0, 240.0))
        );

        // 左 / 上边缘吸附。
        layout.start_panel_press(400.0, 80.0);
        layout.move_panel(20.0, 20.0);
        layout.finish_panel_press();
        assert_eq!(
            layout.active_panel_rect("settings"),
            Some((0.0, 0.0, 320.0, 240.0))
        );
    }

    #[test]
    fn panel_cursor_follows_resize_edges() {
        let layout = panel_layout();
        assert_eq!(
            layout.panel_cursor(40.0, 60.0),
            Some(CursorKind::SizeNwse),
            "左上角"
        );
        assert_eq!(
            layout.panel_cursor(358.0, 298.0),
            Some(CursorKind::SizeNwse),
            "右下角"
        );
        assert_eq!(
            layout.panel_cursor(358.0, 62.0),
            Some(CursorKind::SizeNesw),
            "右上角"
        );
        assert_eq!(
            layout.panel_cursor(200.0, 62.0),
            Some(CursorKind::SizeNs),
            "上边"
        );
        assert_eq!(
            layout.panel_cursor(42.0, 180.0),
            Some(CursorKind::SizeEw),
            "左边"
        );
        assert_eq!(layout.panel_cursor(200.0, 180.0), None, "内容区");
        assert_eq!(layout.panel_cursor(1000.0, 10.0), None, "面板外");
    }

    #[test]
    fn dragging_docks_to_half_screen_near_edges() {
        let mut layout = panel_layout();
        layout.host_size = (640.0, 480.0);
        layout.start_panel_press(100.0, 70.0);
        layout.move_panel(200.0, 70.0);
        layout.finish_panel_press_at(Some((4.0, 200.0)));
        assert_eq!(
            layout.active_panel_rect("settings"),
            Some((0.0, 0.0, 320.0, 300.0)),
            "左边缘停靠成半屏（高度受 max_height 限制）"
        );

        layout.start_panel_press(200.0, 10.0);
        layout.move_panel(400.0, 200.0);
        layout.finish_panel_press_at(Some((300.0, 2.0)));
        assert_eq!(
            layout.active_panel_rect("settings"),
            Some((0.0, 0.0, 400.0, 300.0)),
            "顶部停靠铺满（尺寸受 max_width / max_height 限制）"
        );
    }

    #[test]
    fn dragging_snaps_to_other_panel_edges() {
        let mut layout = AppLayout::parse_with_sources(
            r#"{
                "page": { "children": [
                    { "type": "active_panel", "name": "a", "src": "sub.json",
                      "x": 0, "y": 0, "width": 200, "height": 150 },
                    { "type": "active_panel", "name": "b", "src": "sub.json",
                      "x": 300, "y": 0, "width": 200, "height": 150 }
                ] }
            }"#,
            &[("sub.json", r#"{ "page": { "children": [] } }"#)],
        )
        .expect("两个面板");
        layout.host_size = (800.0, 600.0);
        // a 的右边缘离 b 的左边缘 5 点，应吸附成正好相接。
        layout.start_panel_press(20.0, 10.0);
        layout.move_panel(115.0, 10.0);
        layout.finish_panel_press();
        assert_eq!(
            layout.active_panel_rect("a"),
            Some((100.0, 0.0, 200.0, 150.0))
        );
    }

    #[test]
    fn dragging_ignores_far_away_panel_edges() {
        let mut layout = AppLayout::parse_with_sources(
            r#"{
                "page": { "children": [
                    { "type": "active_panel", "name": "a", "src": "sub.json",
                      "x": 0, "y": 0, "width": 200, "height": 150 },
                    { "type": "active_panel", "name": "b", "src": "sub.json",
                      "x": 107, "y": 500, "width": 200, "height": 150 }
                ] }
            }"#,
            &[("sub.json", r#"{ "page": { "children": [] } }"#)],
        )
        .expect("两个面板");
        layout.host_size = (800.0, 800.0);
        // b 在很下方；它的左边缘坐标虽然接近，但不能把 a 横向吸过去。
        layout.start_panel_press(20.0, 10.0);
        layout.move_panel(115.0, 10.0);
        layout.finish_panel_press();
        assert_eq!(
            layout.active_panel_rect("a"),
            Some((95.0, 0.0, 200.0, 150.0))
        );
    }

    #[test]
    fn expand_animation_shows_the_frame_before_filling_content() {
        let main = r##"{
            "page": { "children": [{
                "type": "active_panel", "name": "settings", "src": "sub.json",
                "x": 40, "y": 60, "width": 320, "height": 240
            }] }
        }"##;
        let sub = r##"{
            "page": { "children": [
                { "type": "text_edit", "name": "input", "text": "x" }
            ] }
        }"##;
        let mut layout =
            AppLayout::parse_with_sources(main, &[("sub.json", sub)]).expect("面板布局");
        layout.host_size = (640.0, 480.0);
        layout.set_active_panel_collapsed("settings", true);

        layout.start_panel_press(72.0, 74.0);
        layout.finish_panel_press();
        assert_eq!(layout.active_panel_collapsed("settings"), Some(false));
        assert!(layout.has_panel_animation(), "启动动画后要安排下一帧");
        let panel = &layout.state.panels["settings"];
        assert!(!panel.content_ready, "展开动画期间只画外框");

        let animation = layout.state.panels["settings"]
            .animation
            .as_ref()
            .expect("展开动画");
        let end = animation.started + animation.duration + Duration::from_millis(1);
        layout.finish_panel_animations(end);
        assert!(layout.state.panels["settings"].content_ready);
        assert!(
            layout.state.panels["settings"].fade_started.is_some(),
            "展开完成后内容开始淡入"
        );

        let fade = layout.state.panels["settings"]
            .fade_started
            .expect("淡入起点");
        layout.finish_panel_animations(fade + PANEL_CONTENT_FADE + Duration::from_millis(1));
        assert!(layout.state.panels["settings"].fade_started.is_none());
    }

    #[test]
    fn panel_snapshot_round_trips_order_geometry_and_nested_state() {
        let main = r##"{
            "page": {
                "layout": { "direction": "column" },
                "children": [
                    { "type": "active_panel", "name": "settings", "src": "settings.json",
                      "x": 40, "y": 60, "width": 320, "height": 240,
                      "max_width": 700, "max_height": 500 },
                    { "type": "active_panel", "name": "notes", "src": "sub.json",
                      "x": 400, "y": 200, "width": 200, "height": 150 }
                ]
            }
        }"##;
        let settings = r##"{
            "page": { "children": [{
                "type": "active_panel", "name": "inner", "src": "sub.json",
                "x": 10, "y": 10, "width": 180, "height": 120
            }] }
        }"##;
        let sub = r#"{ "page": { "children": [] } }"#;
        let sources = [("settings.json", settings), ("sub.json", sub)];
        let mut layout = AppLayout::parse_with_sources(main, &sources).expect("布局");
        layout.host_size = (800.0, 600.0);
        // 把 notes 提到最上层后再按设置面板，验证顺序也进了快照。
        layout.start_panel_press(410.0, 210.0);
        layout.finish_panel_press();
        layout.start_panel_press(100.0, 70.0);
        layout.finish_panel_press();
        layout.set_active_panel_rect("settings", (10.0, 20.0, 300.0, 200.0));
        layout.set_active_panel_collapsed("settings", true);
        let sub = layout.subpage_mut("settings").expect("子页面");
        sub.set_active_panel_rect("inner", (5.0, 6.0, 160.0, 110.0));
        sub.set_active_panel_visible("inner", false);

        let snapshot = layout.panel_snapshot();
        assert_eq!(snapshot.order, ["notes", "settings"]);
        let text = serde_json::to_string(&snapshot).expect("序列化快照");
        let decoded: PanelLayoutSnapshot = serde_json::from_str(&text).expect("反序列化快照");
        assert_eq!(decoded, snapshot);

        let mut restored = AppLayout::parse_with_sources(main, &sources).expect("新布局");
        restored.host_size = (800.0, 600.0);
        restored.apply_panel_snapshot(&decoded);
        assert_eq!(restored.panel_snapshot(), decoded);
        assert_eq!(restored.active_panel_collapsed("settings"), Some(true));
        assert_eq!(
            restored.active_panel_rect("settings"),
            Some((10.0, 20.0, COLLAPSED_WIDTH, COLLAPSED_HEIGHT))
        );
        let sub = restored.subpage("settings").expect("子页面");
        assert_eq!(sub.active_panel_visible("inner"), Some(false));
        assert_eq!(
            sub.active_panel_rect("inner"),
            Some((5.0, 6.0, 160.0, 110.0))
        );
    }

    #[test]
    fn collapse_and_expand_animate_without_changing_logical_state() {
        let mut layout = panel_layout();
        layout.host_size = (640.0, 480.0);
        layout.start_panel_press(340.0, 76.0);
        layout.finish_panel_press();
        assert_eq!(layout.active_panel_collapsed("settings"), Some(true));
        assert_eq!(
            layout.active_panel_rect("settings"),
            Some((40.0, 60.0, COLLAPSED_WIDTH, COLLAPSED_HEIGHT))
        );

        let panel = &layout.state.panels["settings"];
        let animation = panel.animation.as_ref().expect("收缩应有动画");
        let mid = animation.started + animation.duration / 2;
        let visual = panel.visual_rect(mid);
        assert!(visual.width > COLLAPSED_WIDTH && visual.width < 320.0);
        assert!(!panel.visual_collapsed(mid), "动画期间仍画展开面板");
        let end = animation.started + animation.duration + Duration::from_millis(1);
        assert_eq!(panel.visual_rect(end), panel.rect);
        assert!(panel.visual_collapsed(end));
    }
    #[test]
    fn self_drawn_text_edit_builds_and_handles_typing() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "text_edit", "name": "input", "text": "ab" }
                ] }
            }"#,
        )
        .expect("text edit layout");
        layout.host_size = (400.0, 200.0);
        let data = serde_json::json!({});
        let document = panel_view(&mut layout, &data);
        assert!(document.regions.iter().any(|region| region.name == "input"));

        layout.handle_self_drawn_text(
            false,
            false,
            None,
            (0.0, 0.0),
            &AppEvent::RegionClicked("input".to_owned()),
        );
        assert_eq!(layout.state.focused_text.as_deref(), Some("input"));
        assert!(layout.handle_self_drawn_text(
            false,
            false,
            None,
            (0.0, 0.0),
            &AppEvent::Text("c".to_owned())
        ));
        assert_eq!(
            layout.state.text_edits["input"].editor.borrow().text(),
            "abc"
        );
        let events = layout.take_events();
        assert!(events.iter().any(|event| matches!(
            event,
            LayoutEvent::TextChanged { name, text } if name == "input" && text == "abc"
        )));
    }

    #[test]
    fn table_row_text_edit_takes_focus_and_typing() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "children": [{
                    "type": "table",
                    "columns": ["1fr", 120],
                    "header": ["词", "权重"],
                    "row_template": [
                        { "type": "label", "text": "{{text}}" },
                        { "type": "text_edit", "name": "weight", "text": "{{weight}}" }
                    ],
                    "rows": "{{rows}}"
                }] }
            }"#,
        )
        .expect("table layout");
        layout.host_size = (400.0, 200.0);
        let data = serde_json::json!({ "rows": [{ "text": "云朵", "weight": "100" }] });
        let document = panel_view(&mut layout, &data);
        assert!(
            document
                .regions
                .iter()
                .any(|region| region.name == "table.rows[0][1]/weight")
        );
        let content = layout.state.text_edits["table.rows[0][1]/weight"]
            .geometry
            .content
            .get();
        layout.press_text_edit((content.x + 2.0, content.y + 2.0), None, false);
        assert_eq!(
            layout.state.focused_text.as_deref(),
            Some("table.rows[0][1]/weight")
        );
        assert!(layout.handle_self_drawn_text(
            false,
            false,
            None,
            (0.0, 0.0),
            &AppEvent::Text("5".to_owned())
        ));
        let events = layout.take_events();
        assert!(events.iter().any(|event| matches!(
            event,
            LayoutEvent::TextChanged { name, text }
                if name == "table.rows[0][1]/weight" && text.contains('5')
        )));
    }

    #[test]
    fn editable_drop_down_button_uses_self_drawn_editor() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "drop_down_button", "name": "pick", "text": "ab",
                      "editable": true, "width": 180 }
                ] }
            }"#,
        )
        .expect("editable drop down layout");
        layout.host_size = (400.0, 200.0);
        let _ = panel_view(&mut layout, &serde_json::json!({}));
        assert!(layout.state.text_edits.contains_key("pick/edit"));
        layout.handle_self_drawn_text(
            false,
            false,
            None,
            (0.0, 0.0),
            &AppEvent::RegionClicked("pick/edit".to_owned()),
        );
        assert_eq!(layout.state.focused_text.as_deref(), Some("pick/edit"));
        assert!(layout.handle_self_drawn_text(
            false,
            false,
            None,
            (0.0, 0.0),
            &AppEvent::Text("c".to_owned())
        ));
        assert_eq!(
            layout.state.text_edits["pick/edit"].editor.borrow().text(),
            "abc"
        );
    }

    #[test]
    fn editable_combo_box_registers_its_editor() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "combo_box", "name": "pick",
                      "items": ["apple", "banana"], "editable": true }
                ] }
            }"#,
        )
        .expect("editable combo layout");
        layout.host_size = (400.0, 200.0);
        let _ = panel_view(&mut layout, &serde_json::json!({}));
        assert!(layout.state.text_edits.contains_key("pick/edit"));
    }

    #[test]
    fn self_drawn_text_box_supports_vertical_and_line_keys() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "text_box", "name": "input", "text": "abc\ndef\nghi", "height": 100 }
                ] }
            }"#,
        )
        .expect("text box layout");
        layout.host_size = (400.0, 200.0);
        panel_view(&mut layout, &serde_json::json!({}));
        layout.handle_self_drawn_text(
            false,
            false,
            None,
            (0.0, 0.0),
            &AppEvent::RegionClicked("input".to_owned()),
        );
        layout.state.text_edits["input"]
            .editor
            .borrow_mut()
            .set_cursor(cloud_ui_text::Cursor::at(0));
        panel_view(&mut layout, &serde_json::json!({}));

        let down = AppEvent::Key {
            vk: 0x28,
            pressed: true,
        };
        assert!(layout.handle_self_drawn_text(false, false, None, (0.0, 0.0), &down));
        assert_eq!(
            layout.state.text_edits["input"]
                .editor
                .borrow()
                .cursor()
                .caret,
            4
        );
        panel_view(&mut layout, &serde_json::json!({}));

        let end = AppEvent::Key {
            vk: 0x23,
            pressed: true,
        };
        assert!(layout.handle_self_drawn_text(false, false, None, (0.0, 0.0), &end));
        assert_eq!(
            layout.state.text_edits["input"]
                .editor
                .borrow()
                .cursor()
                .caret,
            7
        );

        let ctrl_end = AppEvent::Key {
            vk: 0x23,
            pressed: true,
        };
        assert!(layout.handle_self_drawn_text(false, true, None, (0.0, 0.0), &ctrl_end));
        assert_eq!(
            layout.state.text_edits["input"]
                .editor
                .borrow()
                .cursor()
                .caret,
            11
        );
    }

    #[test]
    fn text_box_defaults_to_rich_text_and_accepts_emoji() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "text_box", "name": "notes", "text": "" }
                ] }
            }"#,
        )
        .expect("text box layout");
        layout.host_size = (400.0, 200.0);
        panel_view(&mut layout, &serde_json::json!({}));
        let state = &layout.state.text_edits["notes"];
        assert_eq!(state.style.text_type, TextType::RichText);
        assert!(!state.style.ligature, "ligature 缺省关闭");
        assert!(state.editor.borrow_mut().insert("😀"));
        assert_eq!(state.editor.borrow().text(), "😀");
    }

    #[test]
    fn text_box_tab_key_function_parses() {
        let cases = [
            ("focus", TabKeyFunction::Focus),
            ("insert", TabKeyFunction::Insert),
            ("indent", TabKeyFunction::Indent),
        ];
        for (value, expected) in cases {
            let json = format!(
                r#"{{ "page": {{ "children": [
                    {{ "type": "text_box", "name": "notes", "text": "", "tab_key_function": "{value}" }}
                ] }} }}"#
            );
            let mut layout = AppLayout::parse(&json).expect("tab_key_function");
            layout.host_size = (400.0, 200.0);
            panel_view(&mut layout, &serde_json::json!({}));
            assert_eq!(layout.state.text_edits["notes"].tab_key_function, expected);
        }

        let bad = r#"{ "page": { "children": [
            { "type": "text_box", "name": "notes", "text": "", "tab_key_function": "wrap" }
        ] } }"#;
        assert!(
            AppLayout::parse(bad).is_err(),
            "只接受 focus / insert / indent"
        );
    }

    #[test]
    fn text_box_tab_key_function_inserts_or_indents() {
        let mut layout = AppLayout::parse(
            r#"{ "page": { "children": [
                { "type": "text_box", "name": "notes", "text": "", "tab_key_function": "insert" }
            ] } }"#,
        )
        .expect("insert tab");
        layout.host_size = (400.0, 200.0);
        panel_view(&mut layout, &serde_json::json!({}));
        layout.focus_text("notes");
        assert!(layout.handle_text_tab(false));
        assert_eq!(
            layout.state.text_edits["notes"].editor.borrow().text(),
            "\t"
        );
        assert!(layout.handle_text_tab(true));
        assert_eq!(
            layout.state.text_edits["notes"].editor.borrow().text(),
            "\t\t"
        );

        let mut layout = AppLayout::parse(
            r#"{ "page": { "children": [
                { "type": "text_box", "name": "notes", "text": "one\ntwo", "tab_key_function": "indent" }
            ] } }"#,
        )
        .expect("indent tab");
        layout.host_size = (400.0, 200.0);
        panel_view(&mut layout, &serde_json::json!({}));
        layout.focus_text("notes");
        layout.state.text_edits["notes"]
            .editor
            .borrow_mut()
            .set_cursor(cloud_ui_text::Cursor::at(5));
        assert!(layout.handle_text_tab(false));
        assert_eq!(
            layout.state.text_edits["notes"].editor.borrow().text(),
            "one\n\ttwo"
        );
        assert!(layout.handle_text_tab(true));
        assert_eq!(
            layout.state.text_edits["notes"].editor.borrow().text(),
            "one\ntwo"
        );
    }

    #[test]
    fn text_box_tab_key_function_focus_leaves_cycle_to_the_outer_handler() {
        let mut layout = AppLayout::parse(
            r#"{ "page": { "children": [
                { "type": "text_box", "name": "notes", "text": "" }
            ] } }"#,
        )
        .expect("default focus tab");
        layout.host_size = (400.0, 200.0);
        panel_view(&mut layout, &serde_json::json!({}));
        layout.focus_text("notes");
        assert!(!layout.handle_text_tab(false), "focus 模式不消费 Tab");
        assert_eq!(
            layout.state.text_edits["notes"].editor.borrow().text(),
            "",
            "focus 模式不应改文字"
        );
    }

    #[test]
    fn text_edit_text_type_parses_and_validates() {
        let cases = [
            (0, TextType::PureText),
            (1, TextType::NumericText),
            (2, TextType::PasswordText),
            (3, TextType::RichText),
        ];
        for (index, expected) in cases {
            let json = format!(
                r#"{{ "page": {{ "children": [ {{ "type": "text_edit", "name": "input", "text": "", "text_type": {index} }} ] }} }}"#
            );
            let mut layout = AppLayout::parse(&json).expect("text_type");
            layout.host_size = (400.0, 200.0);
            panel_view(&mut layout, &serde_json::json!({}));
            assert_eq!(layout.state.text_edits["input"].style.text_type, expected);
        }

        let bad = r#"{ "page": { "children": [
            { "type": "text_edit", "name": "input", "text": "", "text_type": 4 }
        ] } }"#;
        assert!(AppLayout::parse(bad).is_err(), "text_type 只接受 0-3");

        let old = r#"{ "page": { "children": [
            { "type": "text_edit", "name": "input", "text": "", "numeric_mode": true }
        ] } }"#;
        assert!(
            AppLayout::parse(old).is_err(),
            "numeric_mode 已并入 text_type"
        );
    }

    #[test]
    fn text_edit_json_supports_font_family_and_ligature() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "text_edit", "name": "input", "text": "",
                      "font_family": "Cascadia Code", "ligature": true }
                ] }
            }"#,
        )
        .expect("text edit layout");
        layout.host_size = (400.0, 200.0);
        panel_view(&mut layout, &serde_json::json!({}));
        let state = &layout.state.text_edits["input"];
        assert_eq!(state.style.family.as_deref(), Some("Cascadia Code"));
        assert!(state.style.ligature);
    }

    #[test]
    fn text_edit_json_attrs_reach_style_and_editor() {
        let mut layout = AppLayout::parse(
            r##"{
                "page": { "children": [
                    { "type": "text_edit", "name": "input", "text": "",
                      "accessibility": "read_only", "integer_range": [0, 255],
                      "placeholder": "输入", "text_type": 2, "max_length": 6,
                      "background": "#FFFFFF" }
                ] }
            }"##,
        )
        .expect("text edit layout");
        layout.host_size = (400.0, 200.0);
        panel_view(&mut layout, &serde_json::json!({}));
        let state = &layout.state.text_edits["input"];
        assert!(state.style.accessibility.is_read_only());
        assert_eq!(state.style.integer_range, Some((0, 255)));
        assert_eq!(state.style.text_type, TextType::PasswordText);
        assert_eq!(state.style.max_length, Some(6));
        assert_eq!(state.style.placeholder, "输入");
        assert_eq!(state.style.fill, Some(Color::rgb(255, 255, 255)));
        assert!(state.editor.borrow().is_password());
    }

    #[test]
    fn text_edit_read_only_ignores_typing_from_json() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "text_edit", "name": "input", "text": "ab", "accessibility": "read_only" }
                ] }
            }"#,
        )
        .expect("text edit layout");
        layout.host_size = (400.0, 200.0);
        panel_view(&mut layout, &serde_json::json!({}));
        layout.handle_self_drawn_text(
            false,
            false,
            None,
            (0.0, 0.0),
            &AppEvent::RegionClicked("input".to_owned()),
        );
        layout.handle_self_drawn_text(
            false,
            false,
            None,
            (0.0, 0.0),
            &AppEvent::Text("x".to_owned()),
        );
        assert_eq!(
            layout.state.text_edits["input"].editor.borrow().text(),
            "ab"
        );
    }

    #[test]
    fn triple_click_in_text_edit_selects_all() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "text_edit", "name": "input", "text": "abcd" }
                ] }
            }"#,
        )
        .expect("text edit layout");
        layout.host_size = (400.0, 200.0);
        panel_view(&mut layout, &serde_json::json!({}));
        let content = layout.state.text_edits["input"].geometry.content.get();
        let point = (content.x + 2.0, content.y + 2.0);
        for _ in 0..3 {
            layout.press_text_edit(point, None, false);
        }
        let editor = layout.state.text_edits["input"].editor.borrow();
        assert_eq!(editor.cursor().selection(), 0..4);
    }

    #[test]
    fn tab_moves_focus_between_text_edits() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "layout": { "direction": "column" }, "children": [
                    { "type": "text_edit", "name": "first", "text": "" },
                    { "type": "text_edit", "name": "second", "text": "" }
                ] }
            }"#,
        )
        .expect("text edit layout");
        layout.host_size = (400.0, 200.0);
        panel_view(&mut layout, &serde_json::json!({}));
        let tab = AppEvent::Key {
            vk: 0x09,
            pressed: true,
        };
        layout.focus_text("first");
        assert!(layout.handle_self_drawn_text(false, false, None, (0.0, 0.0), &tab));
        assert_eq!(layout.state.focused_text.as_deref(), Some("second"));
        assert!(layout.handle_self_drawn_text(true, false, None, (0.0, 0.0), &tab));
        assert_eq!(layout.state.focused_text.as_deref(), Some("first"));
    }

    #[test]
    fn double_click_drag_extends_by_word() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "text_edit", "name": "input", "text": "one two" }
                ] }
            }"#,
        )
        .expect("text edit layout");
        layout.host_size = (400.0, 200.0);
        panel_view(&mut layout, &serde_json::json!({}));
        let content = layout.state.text_edits["input"].geometry.content.get();
        let point = (content.x + 2.0, content.y + 2.0);
        layout.press_text_edit(point, None, false);
        layout.press_text_edit(point, None, false);
        let editor = layout.state.text_edits["input"].editor.borrow();
        assert_eq!(editor.cursor().selection(), 0..3);
        drop(editor);

        let moved = AppEvent::MouseMoved {
            x: content.x + content.width - 1.0,
            y: content.y + 2.0,
        };
        layout.handle_self_drawn_text(false, false, None, (0.0, 0.0), &moved);
        let editor = layout.state.text_edits["input"].editor.borrow();
        assert_eq!(editor.cursor().selection(), 0..7);
    }

    #[test]
    fn shift_click_extends_text_selection() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "text_edit", "name": "input", "text": "abcd" }
                ] }
            }"#,
        )
        .expect("text edit layout");
        layout.host_size = (400.0, 200.0);
        panel_view(&mut layout, &serde_json::json!({}));
        let content = layout.state.text_edits["input"].geometry.content.get();
        layout.press_text_edit((content.x + 1.0, content.y + 2.0), None, false);
        layout.press_text_edit(
            (content.x + content.width - 1.0, content.y + 2.0),
            None,
            true,
        );
        let editor = layout.state.text_edits["input"].editor.borrow();
        assert_eq!(editor.cursor().selection(), 0..4);
    }

    #[test]
    fn dragging_outside_text_box_scrolls_it() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "text_box", "name": "input", "height": 60,
                      "text": "0\n1\n2\n3\n4\n5\n6\n7" }
                ] }
            }"#,
        )
        .expect("text box layout");
        layout.host_size = (400.0, 200.0);
        panel_view(&mut layout, &serde_json::json!({}));
        let content = layout.state.text_edits["input"].geometry.content.get();
        layout.press_text_edit((content.x + 2.0, content.y + 2.0), None, false);
        assert!(layout.state.text_edits["input"].geometry.scroll.get() == 0.0);
        let outside = AppEvent::MouseMoved {
            x: content.x + 2.0,
            y: content.y + content.height + 20.0,
        };
        layout.handle_self_drawn_text(false, false, None, (0.0, 0.0), &outside);
        assert!(layout.state.text_edits["input"].geometry.scroll.get() > 0.0);
    }

    #[test]
    fn self_drawn_text_edit_mouse_positions_and_drags() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "text_edit", "name": "input", "text": "abcd" }
                ] }
            }"#,
        )
        .expect("text edit layout");
        layout.host_size = (400.0, 200.0);
        panel_view(&mut layout, &serde_json::json!({}));
        let content = layout.state.text_edits["input"].geometry.content.get();
        let press = AppEvent::MouseButton {
            button: MouseButton::Left,
            pressed: true,
            x: content.x + 2.0,
            y: content.y + 2.0,
        };
        layout.handle_self_drawn_text(false, false, None, (0.0, 0.0), &press);
        assert_eq!(layout.state.focused_text.as_deref(), Some("input"));
        assert!(layout.state.text_drag.is_some());

        let pointer = content.x + 40.0;
        let moved = AppEvent::MouseMoved {
            x: pointer,
            y: content.y + 2.0,
        };
        assert!(layout.handle_self_drawn_text(false, false, None, (0.0, 0.0), &moved));
        let editor = layout.state.text_edits["input"].editor.borrow();
        assert!(editor.cursor().has_selection());
        assert_eq!(editor.cursor().selection().end, editor.text().len());
    }
    #[test]
    fn self_drawn_text_edit_ime_preedit_and_commit() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "text_edit", "name": "input", "text": "ab" }
                ] }
            }"#,
        )
        .expect("text edit layout");
        layout.host_size = (400.0, 200.0);
        panel_view(&mut layout, &serde_json::json!({}));
        layout.handle_self_drawn_text(
            false,
            false,
            None,
            (0.0, 0.0),
            &AppEvent::RegionClicked("input".to_owned()),
        );
        assert!(layout.handle_self_drawn_text(
            false,
            false,
            None,
            (0.0, 0.0),
            &AppEvent::ImePreedit("ni".to_owned())
        ));
        {
            let editor = layout.state.text_edits["input"].editor.borrow();
            // IMM32 组合串当正文插入：文本参与排版，光标在组合串末尾。
            assert_eq!(editor.text(), "abni");
            assert_eq!(editor.cursor().caret, 4);
            assert!(editor.preedit().is_none());
        }
        assert!(layout.handle_self_drawn_text(
            false,
            false,
            None,
            (0.0, 0.0),
            &AppEvent::ImeCommit("你".to_owned())
        ));
        {
            let editor = layout.state.text_edits["input"].editor.borrow();
            assert_eq!(editor.text(), "ab你");
            assert!(editor.preedit().is_none());
        }
        assert!(layout.take_events().iter().any(|event| matches!(
            event,
            LayoutEvent::TextChanged { name, text } if name == "input" && text == "ab你"
        )));
    }
    #[test]
    fn ime_preedit_updates_replace_the_previous_composition() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "text_edit", "name": "input", "text": "ab" }
                ] }
            }"#,
        )
        .expect("text edit layout");
        layout.host_size = (400.0, 200.0);
        panel_view(&mut layout, &serde_json::json!({}));
        layout.handle_self_drawn_text(
            false,
            false,
            None,
            (0.0, 0.0),
            &AppEvent::RegionClicked("input".to_owned()),
        );
        for (preedit, expected) in [("n", "abn"), ("ni", "abni"), ("nih", "abnih")] {
            assert!(layout.handle_self_drawn_text(
                false,
                false,
                None,
                (0.0, 0.0),
                &AppEvent::ImePreedit(preedit.to_owned())
            ));
            let editor = layout.state.text_edits["input"].editor.borrow();
            assert_eq!(editor.text(), expected);
            assert_eq!(editor.cursor().caret, expected.len());
            assert!(editor.preedit().is_none());
        }
        // 取消组合：整段组合串删掉，回到原文。
        assert!(layout.handle_self_drawn_text(
            false,
            false,
            None,
            (0.0, 0.0),
            &AppEvent::ImeCancel
        ));
        let editor = layout.state.text_edits["input"].editor.borrow();
        assert_eq!(editor.text(), "ab");
    }
    #[test]
    fn tsf_store_offsets_are_bytes_not_utf16() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "text_edit", "name": "input", "text": "云朵" }
                ] }
            }"#,
        )
        .expect("text edit layout");
        layout.host_size = (400.0, 200.0);
        panel_view(&mut layout, &serde_json::json!({}));
        layout.handle_self_drawn_text(
            false,
            false,
            None,
            (0.0, 0.0),
            &AppEvent::RegionClicked("input".to_owned()),
        );
        // “云你好朵”：光标在“你”之后，字节偏移 3+6=9。
        assert!(layout.handle_self_drawn_text(
            false,
            false,
            None,
            (0.0, 0.0),
            &AppEvent::ImeStore {
                name: "input".to_owned(),
                text: "云你好朵".to_owned(),
                anchor: 9,
                caret: 9,
            },
        ));
        let editor = layout.state.text_edits["input"].editor.borrow();
        assert_eq!(editor.text(), "云你好朵");
        assert_eq!(editor.cursor().caret, 9, "偏移按字节解释，不能再当 UTF-16");
    }
    #[test]
    fn numeric_text_edit_disables_ime_and_rejects_letters() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "text_edit", "name": "count", "text": "1", "text_type": 1 },
                    { "type": "text_edit", "name": "text", "text": "a" }
                ] }
            }"#,
        )
        .expect("layout");
        layout.host_size = (400.0, 200.0);
        panel_view(&mut layout, &serde_json::json!({}));
        layout.handle_self_drawn_text(
            false,
            false,
            None,
            (0.0, 0.0),
            &AppEvent::RegionClicked("count".to_owned()),
        );
        assert_eq!(
            layout.state.text_edits["count"].text_type,
            TextType::NumericText
        );
        assert!(
            layout.text_caret_area().is_none(),
            "数字模式不上报 IME 光标"
        );
        assert!(layout.handle_self_drawn_text(
            false,
            false,
            None,
            (0.0, 0.0),
            &AppEvent::Text("2".to_owned())
        ));
        assert!(layout.handle_self_drawn_text(
            false,
            false,
            None,
            (0.0, 0.0),
            &AppEvent::Text("a".to_owned())
        ));
        assert_eq!(
            layout.state.text_edits["count"].editor.borrow().text(),
            "12"
        );

        layout.handle_self_drawn_text(
            false,
            false,
            None,
            (0.0, 0.0),
            &AppEvent::RegionClicked("text".to_owned()),
        );
        assert!(layout.text_caret_area().is_some(), "普通编辑框仍接 IME");
    }
    #[test]
    fn blur_clears_selection_by_default() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "text_edit", "name": "input", "text": "abc" },
                    { "type": "text_button", "name": "other", "text": "x" }
                ] }
            }"#,
        )
        .expect("layout");
        layout.host_size = (400.0, 200.0);
        panel_view(&mut layout, &serde_json::json!({}));
        layout.handle_self_drawn_text(
            false,
            false,
            None,
            (0.0, 0.0),
            &AppEvent::RegionClicked("input".to_owned()),
        );
        layout.state.text_edits["input"]
            .editor
            .borrow_mut()
            .select_all();
        layout.handle_self_drawn_text(
            false,
            false,
            None,
            (0.0, 0.0),
            &AppEvent::RegionClicked("other".to_owned()),
        );
        let editor = layout.state.text_edits["input"].editor.borrow();
        assert!(!editor.cursor().has_selection(), "缺省取消选中");
        assert_eq!(editor.cursor().caret, 3, "光标位置保留");
    }
    #[test]
    fn blur_keeps_selection_when_requested_and_parses_style_attributes() {
        let mut layout = AppLayout::parse(
            r##"{
                "page": { "children": [
                    { "type": "text_edit", "name": "input", "text": "abc",
                      "keep_selection_on_blur": true,
                      "selection_background": "#11223344",
                      "selection_color": "#FFEEDDCC",
                      "opacity": 0.5,
                      "line_spacing": 10 },
                    { "type": "text_button", "name": "other", "text": "x" }
                ] }
            }"##,
        )
        .expect("layout");
        layout.host_size = (400.0, 200.0);
        panel_view(&mut layout, &serde_json::json!({}));
        layout.handle_self_drawn_text(
            false,
            false,
            None,
            (0.0, 0.0),
            &AppEvent::RegionClicked("input".to_owned()),
        );
        layout.state.text_edits["input"]
            .editor
            .borrow_mut()
            .select_all();
        layout.handle_self_drawn_text(
            false,
            false,
            None,
            (0.0, 0.0),
            &AppEvent::RegionClicked("other".to_owned()),
        );
        let state = &layout.state.text_edits["input"];
        assert!(state.editor.borrow().cursor().has_selection(), "保留选中");
        assert!(state.keep_selection_on_blur);
        assert_eq!(
            state.style.selection_background,
            Some(Color::rgba(0x22, 0x33, 0x44, 0x11)),
            "#AARRGGBB"
        );
        assert_eq!(
            state.style.selection_color,
            Some(Color::rgb(0xEE, 0xDD, 0xCC))
        );
        assert_eq!(state.style.opacity, 128);
        assert_eq!(state.style.line_spacing, 10);
    }

    #[test]
    fn text_edit_without_selection_colors_uses_the_theme_highlight() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "text_edit", "name": "input", "text": "abc" },
                    { "type": "text_box", "name": "box", "height": 60, "text": "x" }
                ] }
            }"#,
        )
        .expect("layout");
        layout.host_size = (400.0, 200.0);
        panel_view(&mut layout, &serde_json::json!({}));
        let theme = Theme::default();
        for name in ["input", "box"] {
            let style = &layout.state.text_edits[name].style;
            assert_eq!(
                style.selection_background,
                Some(theme.accent),
                "{name} 的选中背景应沿用主题强调色"
            );
            assert_eq!(
                style.selection_color,
                Some(theme.accent_text),
                "{name} 的选中文字色应沿用主题的强调色文字"
            );
        }
    }
    #[test]
    fn self_drawn_text_edit_applies_tsf_store_event() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "text_edit", "name": "input", "text": "ab" }
                ] }
            }"#,
        )
        .expect("text edit layout");
        layout.host_size = (400.0, 200.0);
        panel_view(&mut layout, &serde_json::json!({}));
        layout.handle_self_drawn_text(
            false,
            false,
            None,
            (0.0, 0.0),
            &AppEvent::RegionClicked("input".to_owned()),
        );
        // TSF 把组合串写进文本存储，再整段同步回编辑框。
        assert!(layout.handle_self_drawn_text(
            false,
            false,
            None,
            (0.0, 0.0),
            &AppEvent::ImeStore {
                name: "input".to_owned(),
                text: "abni".to_owned(),
                anchor: 4,
                caret: 4,
            },
        ));
        {
            let editor = layout.state.text_edits["input"].editor.borrow();
            assert_eq!(editor.text(), "abni");
            assert_eq!(editor.cursor().caret, 4);
            assert!(editor.preedit().is_none());
        }
        // 只移动选区。
        assert!(layout.handle_self_drawn_text(
            false,
            false,
            None,
            (0.0, 0.0),
            &AppEvent::ImeSelection {
                name: "input".to_owned(),
                anchor: 1,
                caret: 3,
            },
        ));
        {
            let editor = layout.state.text_edits["input"].editor.borrow();
            assert_eq!(editor.cursor().anchor, 1);
            assert_eq!(editor.cursor().caret, 3);
        }
    }

    #[test]
    fn scrollable_page_visibility_skips_hidden_pages() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "scroll": false, "children": [
                    {
                        "type": "scrollable_page",
                        "name": "hidden",
                        "height": 100,
                        "visible": false,
                        "children": [{ "type": "label", "text": "隐藏页" }]
                    },
                    {
                        "type": "scrollable_page",
                        "name": "shown",
                        "height": 100,
                        "visible": "{{show_page}}",
                        "children": [{ "type": "label", "text": "显示页" }]
                    }
                ] }
            }"#,
        )
        .expect("可滚动页面可见性布局");

        let hidden = panel_view(&mut layout, &serde_json::json!({ "show_page": false }));
        assert!(!contains_text(&hidden.elements, "隐藏页"));
        assert!(!contains_text(&hidden.elements, "显示页"));

        let shown = panel_view(&mut layout, &serde_json::json!({ "show_page": true }));
        assert!(contains_text(&shown.elements, "显示页"));
        assert!(!contains_text(&shown.elements, "隐藏页"));
    }

    #[test]
    fn scrollable_page_is_visible_by_default() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "scroll": false, "children": [
                    {
                        "type": "scrollable_page",
                        "name": "page",
                        "height": 100,
                        "children": [{ "type": "label", "text": "默认可见" }]
                    }
                ] }
            }"#,
        )
        .expect("默认可见的可滚动页面");
        let document = panel_view(&mut layout, &serde_json::json!({}));
        assert!(contains_text(&document.elements, "默认可见"));
    }

    #[test]
    fn scrollable_page_visible_must_be_bool_or_binding() {
        let error = AppLayout::parse(
            r#"{
                "page": { "children": [
                    {
                        "type": "scrollable_page",
                        "name": "page",
                        "height": 100,
                        "visible": "yes",
                        "children": []
                    }
                ] }
            }"#,
        )
        .expect_err("visible 写错");
        assert!(error.to_string().contains("visible"));
    }

    #[test]
    fn hint_box_builds_icon_and_hit_region() {
        let mut layout = AppLayout::parse(
            r##"{
                "page": { "scroll": false, "children": [
                    {
                        "type": "hint_box",
                        "name": "hint",
                        "hint_text": "这是注解",
                        "hint_text_color": "#FF112233",
                        "hint_text_font": { "name": "Microsoft YaHei", "size": 14, "style": "bold" }
                    }
                ] }
            }"##,
        )
        .expect("hint_box 布局");
        let document = build_document(&mut layout, 400.0, 200.0);
        assert!(document.regions.iter().any(|region| region.name == "hint"));
        assert!(layout.state.hints.contains_key("hint"));
    }

    #[test]
    fn hint_box_font_style_must_be_known() {
        let error = AppLayout::parse(
            r##"{
                "page": { "children": [
                    {
                        "type": "hint_box",
                        "name": "hint",
                        "hint_text": "注解",
                        "hint_text_font": { "name": "Microsoft YaHei", "size": 13, "style": "thin" }
                    }
                ] }
            }"##,
        )
        .expect_err("未知字型");
        assert!(error.to_string().contains("hint_text_font.style"));
    }

    #[test]
    fn active_panel_hint_box_is_registered_in_sublayout() {
        let mut layout = AppLayout::parse_with_sources(
            r#"{
                "page": { "children": [
                    { "type": "active_panel", "name": "panel", "src": "sub.json",
                      "x": 0, "y": 0, "width": 300, "height": 200 }
                ] }
            }"#,
            &[(
                "sub.json",
                r#"{
                    "page": { "children": [
                        { "type": "hint_box", "name": "hint", "hint_text": "子页面注解" }
                    ] }
                }"#,
            )],
        )
        .expect("带 hint_box 的子页面");
        let _ = build_document(&mut layout, 800.0, 600.0);
        let panel = &layout.state.panels["panel"];
        assert!(panel.layout.state.hints.contains_key("panel/hint"));
    }

    #[test]
    fn hint_box_requires_text() {
        let error = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "hint_box", "name": "hint" }
                ] }
            }"#,
        )
        .expect_err("hint_box 缺 hint_text");
        assert!(error.to_string().contains("hint_box"));
    }

    #[test]
    fn scrollable_page_subpage_loads_from_sources() {
        let mut layout = AppLayout::parse_with_sources(
            r#"{
                "page": { "scroll": false, "children": [
                    {
                        "type": "scrollable_page",
                        "name": "page",
                        "height": 100,
                        "subpage": "sub.json"
                    }
                ] }
            }"#,
            &[(
                "sub.json",
                r#"{
                    "page": {
                        "layout": { "direction": "column", "gap": 4 },
                        "children": [{ "type": "label", "text": "子页面内容" }]
                    }
                }"#,
            )],
        )
        .expect("scrollable_page 子页面");
        let document = build_document(&mut layout, 400.0, 200.0);
        assert!(contains_text(&document.elements, "子页面内容"));
    }

    #[test]
    fn scrollable_page_rejects_children_with_subpage() {
        let error = AppLayout::parse_with_sources(
            r#"{
                "page": { "children": [
                    {
                        "type": "scrollable_page",
                        "name": "page",
                        "height": 100,
                        "subpage": "sub.json",
                        "children": [{ "type": "label", "text": "内联内容" }]
                    }
                ] }
            }"#,
            &[("sub.json", r#"{ "page": { "children": [] } }"#)],
        )
        .expect_err("children 与 subpage 同时出现");
        assert!(error.to_string().contains("不能同时"));
    }

    #[test]
    fn list_box_items_bind_from_data() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "scroll": false, "children": [
                    {
                        "type": "list_box",
                        "name": "list",
                        "height": 120,
                        "items": "{{rows}}"
                    }
                ] }
            }"#,
        )
        .expect("list_box items 绑定");
        let data = serde_json::json!({
            "rows": [
                { "title": "甲", "detail": "A", "action": "row-a" },
                "乙"
            ]
        });
        layout.validate_data(&data).expect("绑定数据");
        let document = build_document_with_data(&mut layout, &data, 400.0, 300.0);
        let list = document
            .elements
            .iter()
            .find_map(|element| match element {
                cloud_ui_render::Element::ListBox(list) => Some(list),
                _ => None,
            })
            .expect("列表盒元素");
        assert_eq!(list.row_count, 2);
        assert_eq!(list.rows.len(), 2);
        let row_text = |needle: &str| {
            list.rows.iter().any(|row| {
                row.elements.iter().any(|element| {
                    matches!(
                        element,
                        cloud_ui_render::Element::Text { text, .. } if text == needle
                    ) || match element {
                        cloud_ui_render::Element::SelfDrawingPanel(panel) => {
                            contains_text(&panel.children, needle)
                        }
                        _ => false,
                    }
                })
            })
        };
        assert!(row_text("甲"));
        assert!(row_text("A"));
        assert!(row_text("乙"));
        assert!(document.regions.iter().any(|region| region.name == "row-a"));
        assert!(
            document
                .regions
                .iter()
                .any(|region| region.name == "list#1")
        );
    }

    #[test]
    fn combo_box_items_bind_from_data() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "scroll": false, "children": [
                    {
                        "type": "combo_box",
                        "name": "options",
                        "items": "{{opts}}",
                        "selected": 1
                    }
                ] }
            }"#,
        )
        .expect("combo_box items 绑定");
        let data = serde_json::json!({ "opts": ["一", "二", "三"] });
        layout.validate_data(&data).expect("绑定数据");
        build_document_with_data(&mut layout, &data, 400.0, 300.0);
        let combo = &layout.state.combos["options"];
        assert_eq!(combo.items(), ["一", "二", "三"]);
        assert_eq!(combo.selected(), Some(1));
    }

    #[test]
    fn list_and_combo_accept_max_visible_items() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "scroll": false, "children": [
                    {
                        "type": "list_box",
                        "name": "list",
                        "max_visible_items": 3,
                        "items": ["A", "B", "C", "D"]
                    },
                    {
                        "type": "combo_box",
                        "name": "options",
                        "max_visible_items": 2,
                        "items": ["一", "二", "三"]
                    }
                ] }
            }"#,
        )
        .expect("max_visible_items 应可解析");
        let data = serde_json::json!({});
        layout.validate_data(&data).expect("数据应通过");
        let document = build_document_with_data(&mut layout, &data, 400.0, 300.0);
        // 4 项只显示 3 行：3 × 32 + 边框 / 内衬 10。
        let list = document
            .elements
            .iter()
            .find_map(|element| match element {
                cloud_ui_render::Element::ListBox(list) => Some(list),
                _ => None,
            })
            .expect("list_box 应画出来");
        assert!((list.height - 106.0).abs() < 0.01, "height={}", list.height);
        assert_eq!(
            layout.state.combos["options"]
                .style()
                .list
                .max_visible_items,
            2
        );
    }

    #[test]
    fn table_header_and_rows_bind_from_data() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "scroll": false, "children": [
                    {
                        "type": "table",
                        "columns": ["1fr", "1fr"],
                        "header": "{{header}}",
                        "rows": "{{rows}}"
                    }
                ] }
            }"#,
        )
        .expect("table 绑定");
        let data = serde_json::json!({
            "header": ["名称", "说明"],
            "rows": [["甲", "A"], ["乙", "B"]]
        });
        layout.validate_data(&data).expect("绑定数据");
        let document = build_document_with_data(&mut layout, &data, 400.0, 300.0);
        for needle in ["名称", "说明", "甲", "A", "乙", "B"] {
            assert!(contains_text(&document.elements, needle), "缺少 {needle}");
        }
    }

    #[test]
    fn table_cells_accept_nested_nodes() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "scroll": false, "children": [{
                    "type": "table",
                    "columns": ["1fr", "1fr", 120],
                    "header": ["名称", "说明", "操作"],
                    "rows": [
                        [
                            "甲",
                            "第一行",
                            {
                                "cell": {
                                    "type": "text_button",
                                    "name": "remove",
                                    "text": "删除"
                                }
                            }
                        ],
                        [
                            "乙",
                            { "type": "label", "text": "内联标签" },
                            {
                                "cell": [
                                    { "type": "switch", "name": "toggle", "value": true }
                                ]
                            }
                        ]
                    ]
                }] }
            }"#,
        )
        .expect("table 嵌套单元格");
        let document = build_document(&mut layout, 500.0, 400.0);
        for needle in ["名称", "甲", "第一行", "删除", "乙", "内联标签"] {
            assert!(contains_text(&document.elements, needle), "缺少 {needle}");
        }
        assert!(
            document
                .regions
                .iter()
                .any(|region| region.name == "table.rows[0][2]/remove"),
            "单元格按钮名应按单元格路径加前缀"
        );
        assert!(
            document
                .regions
                .iter()
                .any(|region| region.name == "table.rows[1][2]/toggle")
        );
    }

    #[test]
    fn table_bound_rows_accept_nested_nodes() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "scroll": false, "children": [{
                    "type": "table",
                    "columns": ["1fr", 100],
                    "rows": "{{rows}}"
                }] }
            }"#,
        )
        .expect("table 绑定");
        let data = serde_json::json!({
            "rows": [
                ["甲", { "cell": { "type": "text_button", "name": "remove", "text": "删除" } }]
            ]
        });
        layout.validate_data(&data).expect("绑定数据");
        let document = build_document_with_data(&mut layout, &data, 400.0, 300.0);
        assert!(contains_text(&document.elements, "删除"));
        assert!(
            document
                .regions
                .iter()
                .any(|region| region.name == "table.rows[0][1]/remove")
        );
    }

    #[test]
    fn image_node_loads_file_and_registered_pixmap() {
        let asset = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/cloud-ui-demo-256.png"
        );
        let json = serde_json::json!({
            "page": { "scroll": false, "children": [
                { "type": "image", "src": asset, "width": 32 }
            ] }
        })
        .to_string();
        let mut layout = AppLayout::parse(&json).expect("文件图片");
        let document = build_document(&mut layout, 300.0, 100.0);
        assert!(
            document
                .elements
                .iter()
                .any(|element| matches!(element, cloud_ui_render::Element::StaticImage(_)))
        );

        let mut layout = AppLayout::parse(
            r#"{
                "page": { "scroll": false, "children": [
                    { "type": "image", "name": "pic" }
                ] }
            }"#,
        )
        .expect("运行时图片");
        layout.set_image("pic", Arc::new(Pixmap::new(8, 4).expect("pixmap")));
        let document = build_document(&mut layout, 300.0, 100.0);
        assert!(
            document
                .elements
                .iter()
                .any(|element| matches!(element, cloud_ui_render::Element::StaticImage(_)))
        );
        assert!(layout.remove_image("pic"));
        assert!(!layout.remove_image("pic"));
    }

    #[test]
    fn image_src_binding_is_validated_as_text() {
        let layout = AppLayout::parse(
            r#"{
                "page": { "scroll": false, "children": [
                    { "type": "image", "src": "{{preview}}" }
                ] }
            }"#,
        )
        .expect("image 绑定");
        let errors = layout
            .validate_data(&serde_json::json!({}))
            .expect_err("缺路径");
        assert!(
            errors
                .iter()
                .any(|error| error.path == "preview" && error.expected == "text")
        );
    }

    #[test]
    fn color_box_builds_and_binds_color() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "scroll": false, "children": [
                    {
                        "type": "color_box",
                        "name": "color",
                        "color": "{{theme.color}}",
                        "use_opacity": "{{alpha}}"
                    }
                ] }
            }"#,
        )
        .expect("color_box 布局");
        let data = serde_json::json!({
            "theme": { "color": "#FF112233" },
            "alpha": true
        });
        layout.validate_data(&data).expect("绑定数据");
        let document = build_document_with_data(&mut layout, &data, 400.0, 200.0);
        assert!(document.regions.iter().any(|region| region.name == "color"));
        assert_eq!(
            layout.color_box_color("color"),
            Some(Rgba::new(0x11, 0x22, 0x33, 0xFF))
        );

        let errors = layout
            .validate_data(&serde_json::json!({ "theme": { "color": 1 }, "alpha": "yes" }))
            .expect_err("color_box 绑定类型错误");
        assert!(errors.iter().any(|error| error.path == "theme.color"));
        assert!(errors.iter().any(|error| error.path == "alpha"));
    }

    #[test]
    fn font_box_builds_and_binds_selection() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "scroll": false, "children": [
                    {
                        "type": "font_box",
                        "name": "font",
                        "size": "{{size}}",
                        "bold": "{{bold}}",
                        "italic": true
                    }
                ] }
            }"#,
        )
        .expect("font_box 布局");
        let data = serde_json::json!({ "size": 22, "bold": true });
        layout.validate_data(&data).expect("绑定数据");
        let document = build_document_with_data(&mut layout, &data, 400.0, 200.0);
        assert!(document.regions.iter().any(|region| region.name == "font"));
        let selection = layout.font_box_selection("font").expect("字体选择");
        assert_eq!(selection.size, 22);
        assert!(selection.bold);
        assert!(selection.italic);
        assert!(!selection.family.is_empty());

        let errors = layout
            .validate_data(&serde_json::json!({ "size": "big", "bold": 1 }))
            .expect_err("font_box 绑定类型错误");
        assert!(errors.iter().any(|error| error.path == "size"));
        assert!(errors.iter().any(|error| error.path == "bold"));
    }

    #[test]
    fn focus_order_skips_disabled_and_cycles() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "scroll": false, "children": [
                    { "type": "button", "name": "a", "text": "A" },
                    {
                        "type": "check_box",
                        "name": "off",
                        "value": false,
                        "enabled": false
                    },
                    { "type": "switch", "name": "s", "value": false },
                    { "type": "text_edit", "name": "t", "text": "" }
                ] }
            }"#,
        )
        .expect("焦点布局");
        build_document(&mut layout, 400.0, 300.0);
        let names: Vec<&str> = layout
            .state
            .focus_order
            .iter()
            .map(|entry| entry.name.as_str())
            .collect();
        assert_eq!(names, ["a", "s", "t"]);

        assert!(layout.cycle_focus(false));
        assert_eq!(layout.state.focused_control.as_deref(), Some("a"));
        assert!(layout.cycle_focus(false));
        assert_eq!(layout.state.focused_control.as_deref(), Some("s"));
        assert!(layout.cycle_focus(false));
        assert_eq!(layout.state.focused_text.as_deref(), Some("t"));
        assert_eq!(layout.state.focused_control, None);
        assert!(layout.cycle_focus(true));
        assert_eq!(layout.state.focused_control.as_deref(), Some("s"));
    }

    #[test]
    fn text_style_tokens_and_weight_reach_elements() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "scroll": false, "children": [
                    {
                        "type": "label",
                        "text": "错误",
                        "color": "danger",
                        "size": 20,
                        "weight": 700,
                        "italic": true,
                        "font_family": "Arial"
                    },
                    {
                        "type": "text_block",
                        "text": "警告说明",
                        "color": "warning",
                        "size": 13,
                        "weight": 600,
                        "line_spacing": 4
                    }
                ] }
            }"#,
        )
        .expect("文本样式布局");
        let document = build_document(&mut layout, 400.0, 300.0);
        let theme = Theme::default();
        let label = document
            .elements
            .iter()
            .find_map(|element| match element {
                cloud_ui_render::Element::StyledText {
                    text,
                    size,
                    color,
                    weight,
                    italic,
                    family,
                    ..
                } if text == "错误" => Some((*size, *color, *weight, *italic, family.clone())),
                _ => None,
            })
            .expect("带字重的 label");
        assert_eq!(label.0, 20.0);
        assert_eq!(label.1, theme.danger);
        assert_eq!(label.2, 700);
        assert!(label.3);
        assert_eq!(label.4.as_deref(), Some("Arial"));

        let block = document
            .elements
            .iter()
            .find_map(|element| match element {
                cloud_ui_render::Element::TextBlock(block) if block.text == "警告说明" => {
                    Some(block)
                }
                _ => None,
            })
            .expect("text_block");
        assert_eq!(block.color, theme.warning);
        assert_eq!(block.size, 13.0);
        assert_eq!(block.weight, 600);
        assert_eq!(block.line_spacing, 4.0);
    }

    #[test]
    fn text_style_rejects_bad_color_and_weight() {
        let layout = AppLayout::parse(
            r#"{
                "page": { "scroll": false, "children": [
                    { "type": "label", "text": "x", "color": "nope", "weight": 50 }
                ] }
            }"#,
        );
        // 颜色先报错；weight 的校验单独再跑一次。
        assert!(layout.is_err());
        let layout = AppLayout::parse(
            r#"{
                "page": { "scroll": false, "children": [
                    { "type": "label", "text": "x", "weight": 50 }
                ] }
            }"#,
        );
        assert!(layout.is_err());
    }

    #[test]
    fn collection_bindings_are_validated() {
        let layout = AppLayout::parse(
            r#"{
                "page": { "scroll": false, "children": [
                    { "type": "list_box", "name": "list", "items": "{{rows}}" }
                ] }
            }"#,
        )
        .expect("list_box items 绑定");

        let missing = layout
            .validate_data(&serde_json::json!({}))
            .expect_err("缺少数组应报错");
        assert!(missing.iter().any(|error| error.path == "rows"));

        let wrong_type = layout
            .validate_data(&serde_json::json!({ "rows": "nope" }))
            .expect_err("不是数组应报错");
        assert!(
            wrong_type
                .iter()
                .any(|error| error.path == "rows" && error.actual == "string")
        );

        let bad_item = layout
            .validate_data(&serde_json::json!({ "rows": [{ "detail": "缺 title" }] }))
            .expect_err("数组元素不合法应报错");
        assert!(
            bad_item
                .iter()
                .any(|error| error.path == "rows" && error.actual == "数组元素类型不符")
        );
    }

    #[test]
    fn visible_false_node_is_skipped_without_gap() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "scroll": false, "children": [{
                    "type": "stem",
                    "layout": { "direction": "row", "gap": 10 },
                    "children": [
                        { "type": "label", "text": "甲" },
                        { "type": "label", "text": "乙", "visible": false },
                        { "type": "label", "text": "丙" }
                    ]
                }] }
            }"#,
        )
        .expect("通用可见性布局");
        let document = build_document(&mut layout, 400.0, 200.0);
        assert!(!contains_text(&document.elements, "乙"), "隐藏节点不应构建");

        let text_rect = |needle: &str| {
            document.elements.iter().find_map(|element| match element {
                cloud_ui_render::Element::Text { x, text, size, .. } if text == needle => {
                    Some((*x, *size))
                }
                _ => None,
            })
        };
        let (first_x, size) = text_rect("甲").expect("甲");
        let (third_x, _) = text_rect("丙").expect("丙");
        let expected = first_x + 0.6 * size + 10.0;
        assert!(
            (third_x - expected).abs() < 0.2,
            "隐藏节点不应留下间距：{third_x} vs {expected}"
        );
    }

    #[test]
    fn visible_binding_toggles_nodes_and_validates_bool() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "scroll": false, "children": [
                    { "type": "label", "text": "条件显示", "visible": "{{show}}" }
                ] }
            }"#,
        )
        .expect("visible 绑定布局");

        let hidden = build_document_with_data(
            &mut layout,
            &serde_json::json!({ "show": false }),
            300.0,
            100.0,
        );
        assert!(!contains_text(&hidden.elements, "条件显示"));
        let shown = build_document_with_data(
            &mut layout,
            &serde_json::json!({ "show": true }),
            300.0,
            100.0,
        );
        assert!(contains_text(&shown.elements, "条件显示"));

        let errors = layout
            .validate_data(&serde_json::json!({ "show": "yes" }))
            .expect_err("visible 绑定必须是 bool");
        assert!(
            errors
                .iter()
                .any(|error| error.path == "show" && error.expected == "bool")
        );
    }

    #[test]
    fn enabled_binding_disables_combo_and_validates_bool() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "scroll": false, "children": [
                    {
                        "type": "combo_box",
                        "name": "choice",
                        "items": ["一"],
                        "enabled": "{{on}}"
                    }
                ] }
            }"#,
        )
        .expect("combo enabled 绑定");

        let _ = build_document_with_data(
            &mut layout,
            &serde_json::json!({ "on": true }),
            300.0,
            100.0,
        );
        assert!(layout.state.combos["choice"].is_enabled());
        let _ = build_document_with_data(
            &mut layout,
            &serde_json::json!({ "on": false }),
            300.0,
            100.0,
        );
        assert!(!layout.state.combos["choice"].is_enabled());

        let errors = layout
            .validate_data(&serde_json::json!({ "on": 1 }))
            .expect_err("enabled 绑定必须是 bool");
        assert!(
            errors
                .iter()
                .any(|error| error.path == "on" && error.expected == "bool")
        );
    }

    #[test]
    fn list_box_subpage_row_template_builds_rows() {
        let mut layout = AppLayout::parse_with_sources(
            r#"{
                "page": { "scroll": false, "children": [
                    {
                        "type": "list_box",
                        "name": "list",
                        "height": 120,
                        "items": [
                            { "title": "甲", "detail": "A" },
                            { "title": "乙", "detail": "B" }
                        ],
                        "subpage": "row.json"
                    }
                ] }
            }"#,
            &[(
                "row.json",
                r#"{
                    "page": {
                        "layout": { "direction": "row", "gap": 8, "padding": 4 },
                        "children": [
                            { "type": "label", "text": "{{title}}" },
                            { "type": "flex_spacer" },
                            { "type": "label", "text": "{{detail}}" }
                        ]
                    }
                }"#,
            )],
        )
        .expect("list_box 行模板");
        let document = build_document(&mut layout, 400.0, 300.0);
        let list = document
            .elements
            .iter()
            .find_map(|element| match element {
                cloud_ui_render::Element::ListBox(list) => Some(list),
                _ => None,
            })
            .expect("列表盒元素");
        let row_text = |needle: &str| {
            list.rows.iter().any(|row| {
                row.elements.iter().any(|element| {
                    matches!(
                        element,
                        cloud_ui_render::Element::Text { text, .. } if text == needle
                    )
                })
            })
        };
        assert!(row_text("甲"));
        assert!(row_text("乙"));
        assert!(row_text("A"));
        assert!(row_text("B"));
        assert!(
            document
                .regions
                .iter()
                .any(|region| region.name == "list#0")
        );
        assert!(
            document
                .regions
                .iter()
                .any(|region| region.name == "list#1")
        );
        assert!(
            document.regions.iter().all(
                |region| region.name.starts_with("list#") || region.name.starts_with("window.")
            ),
            "行模板内的静态元素不应产生命中区域：{:?}",
            document
                .regions
                .iter()
                .map(|region| region.name.as_str())
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn list_box_row_template_rejects_dynamic_controls() {
        let error = AppLayout::parse_with_sources(
            r#"{
                "page": { "scroll": false, "children": [
                    {
                        "type": "list_box",
                        "name": "list",
                        "height": 120,
                        "items": [{ "title": "甲" }],
                        "subpage": "row.json"
                    }
                ] }
            }"#,
            &[(
                "row.json",
                r#"{
                    "page": {
                        "layout": { "direction": "row", "gap": 8 },
                        "children": [
                            { "type": "label", "text": "{{title}}" },
                            { "type": "text_button", "name": "remove", "text": "删除" }
                        ]
                    }
                }"#,
            )],
        )
        .expect_err("行模板不允许按钮");

        let message = error.to_string();
        assert!(
            message.contains("list_box list 行模板 row.json"),
            "{message}"
        );
        assert!(message.contains("text_button"), "{message}");
        assert!(message.contains("table"), "{message}");
    }

    #[test]
    fn list_box_row_template_rejects_nested_dynamic_controls() {
        let error = AppLayout::parse_with_sources(
            r#"{
                "page": { "scroll": false, "children": [
                    {
                        "type": "list_box",
                        "name": "list",
                        "height": 120,
                        "items": [{ "title": "甲" }],
                        "subpage": "row.json"
                    }
                ] }
            }"#,
            &[(
                "row.json",
                r#"{
                    "page": {
                        "layout": { "direction": "column" },
                        "children": [
                            {
                                "type": "panel",
                                "children": [
                                    { "type": "label", "text": "{{title}}" },
                                    { "type": "switch", "name": "on" }
                                ]
                            }
                        ]
                    }
                }"#,
            )],
        )
        .expect_err("嵌套开关也不允许");

        let message = error.to_string();
        assert!(message.contains("children[0]/children[1]"), "{message}");
        assert!(message.contains("switch"), "{message}");
    }

    #[test]
    fn raising_a_panel_emits_layer_event() {
        let mut layout = AppLayout::parse_with_sources(
            r#"{
                "page": { "children": [
                    { "type": "active_panel", "name": "a", "src": "sub.json",
                      "x": 0, "y": 0, "width": 200, "height": 150 },
                    { "type": "active_panel", "name": "b", "src": "sub.json",
                      "x": 220, "y": 0, "width": 200, "height": 150 }
                ] }
            }"#,
            &[("sub.json", r#"{ "page": { "children": [] } }"#)],
        )
        .expect("两个面板");
        layout.start_panel_press(20.0, 10.0);
        assert!(matches!(
            layout.take_events().as_slice(),
            [LayoutEvent::ActivePanelLayerChanged { name }] if name == "a"
        ));
        assert_eq!(layout.state.panel_order, ["b", "a"]);
    }

    #[test]
    fn text_edit_accessibility_parses_and_disabled_skips_focus() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "text_edit", "name": "full", "text": "a" },
                    { "type": "text_edit", "name": "read", "text": "b", "accessibility": "read_only" },
                    { "type": "text_edit", "name": "off", "text": "c", "accessibility": "disabled" }
                ] }
            }"#,
        )
        .expect("accessibility");
        layout.host_size = (400.0, 200.0);
        panel_view(&mut layout, &serde_json::json!({}));
        assert_eq!(
            layout.state.text_edits["full"].style.accessibility,
            TextAccessibility::Full
        );
        assert_eq!(
            layout.state.text_edits["read"].style.accessibility,
            TextAccessibility::ReadOnly
        );
        assert_eq!(
            layout.state.text_edits["off"].style.accessibility,
            TextAccessibility::Disabled
        );
        assert!(!layout.focus("off"), "禁用编辑框不可聚焦");
        assert!(layout.focus("read"), "只读编辑框仍可聚焦");
        assert_eq!(layout.state.focused_text.as_deref(), Some("read"));
        assert!(
            layout
                .state
                .focus_order
                .iter()
                .all(|entry| entry.name != "off"),
            "禁用编辑框不进入焦点顺序"
        );
        layout.state.focused_text = None;
        layout.handle_self_drawn_text(
            false,
            false,
            None,
            (0.0, 0.0),
            &AppEvent::RegionClicked("off".to_owned()),
        );
        assert_eq!(
            layout.state.focused_text, None,
            "点击禁用编辑框不能获得焦点"
        );
    }

    #[test]
    fn text_edit_accessibility_accepts_string_binding() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "text_edit", "name": "input", "text": "a",
                      "accessibility": "{{accessibility}}" }
                ] }
            }"#,
        )
        .expect("bound accessibility");
        layout.host_size = (400.0, 200.0);
        panel_view(
            &mut layout,
            &serde_json::json!({ "accessibility": "disabled" }),
        );
        assert_eq!(
            layout.state.text_edits["input"].style.accessibility,
            TextAccessibility::Disabled
        );
        assert!(
            layout
                .validate_data(&serde_json::json!({ "accessibility": "nope" }))
                .is_err()
        );
    }

    #[test]
    fn labeled_controls_build_full_row_hit_area() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "check_box_with_label", "name": "check", "value": true, "text": "勾选我" },
                    { "type": "radio_button_with_label", "name": "radio", "group": "g",
                      "index": 2, "value": true, "text": "选我" },
                    { "type": "switch_with_label", "name": "switch", "value": false, "text": "打开" }
                ] }
            }"#,
        )
        .expect("labeled controls");
        layout.host_size = (400.0, 200.0);
        let document = panel_view(&mut layout, &serde_json::json!({}));
        for name in ["check", "radio", "switch"] {
            assert!(
                layout
                    .state
                    .focus_order
                    .iter()
                    .any(|entry| entry.name == name),
                "{name} 应进入焦点顺序"
            );
            let regions: Vec<_> = document
                .regions
                .iter()
                .filter(|region| region.name == name)
                .collect();
            assert!(!regions.is_empty(), "{name} 应有命中区域");
            let full_width = regions.iter().any(|region| match region.shape {
                cloud_ui_render::HitShape::Rect(rect) => rect.width > 40.0,
                _ => false,
            });
            assert!(full_width, "{name} 的命中区域应覆盖整行");
        }
        let check = document
            .regions
            .iter()
            .find(|region| region.name == "check")
            .expect("check region");
        assert!(
            check
                .handlers
                .iter()
                .any(|(event, value)| event == "check_box_value" && value == "true")
        );
        assert!(
            layout
                .state
                .focus_order
                .iter()
                .any(|entry| entry.name == "radio" && entry.group.as_deref() == Some("g"))
        );
    }

    #[test]
    fn labeled_control_disabled_blocks_click_and_focus() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "switch_with_label", "name": "switch", "value": true,
                      "enabled": false, "text": "不可用" }
                ] }
            }"#,
        )
        .expect("disabled labeled switch");
        layout.host_size = (400.0, 200.0);
        let document = panel_view(&mut layout, &serde_json::json!({}));
        let region = document
            .regions
            .iter()
            .find(|region| region.name == "switch")
            .expect("switch region");
        assert!(region.handlers.iter().any(|(event, _)| event == "disabled"));
        assert!(
            layout
                .state
                .focus_order
                .iter()
                .all(|entry| entry.name != "switch")
        );
    }

    #[test]
    fn table_row_template_resolves_row_objects_and_nested_controls() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "children": [
                    {
                        "type": "table",
                        "columns": ["1fr", 90, 80],
                        "header": ["名称", "状态", "操作"],
                        "row_template": [
                            { "type": "label", "text": "{{name}}" },
                            { "type": "switch", "name": "enabled", "value": "{{enabled}}" },
                            { "type": "text_button", "name": "remove", "text": "移除" }
                        ],
                        "rows": "{{items}}"
                    }
                ] }
            }"#,
        )
        .expect("row template");
        layout.host_size = (600.0, 300.0);
        let document = panel_view(
            &mut layout,
            &serde_json::json!({
                "items": [
                    { "name": "甲", "enabled": true },
                    { "name": "乙", "enabled": false }
                ]
            }),
        );
        assert!(any_element(&document.elements, &|element| matches!(
            element,
            cloud_ui_render::Element::Text { text, .. } if text == "甲"
        )));
        assert!(any_element(&document.elements, &|element| matches!(
            element,
            cloud_ui_render::Element::Text { text, .. } if text == "乙"
        )));
        let switch_true = document
            .regions
            .iter()
            .find(|region| region.name == "table.rows[0][1]/enabled")
            .expect("row 0 switch");
        assert!(
            switch_true
                .handlers
                .iter()
                .any(|(event, value)| event == "switch_value" && value == "true")
        );
        let switch_false = document
            .regions
            .iter()
            .find(|region| region.name == "table.rows[1][1]/enabled")
            .expect("row 1 switch");
        assert!(
            switch_false
                .handlers
                .iter()
                .any(|(event, value)| event == "switch_value" && value == "false")
        );
        assert!(
            document
                .regions
                .iter()
                .any(|region| region.name == "table.rows[1][2]/remove")
        );
    }

    #[test]
    fn table_row_template_rejects_too_many_columns_and_bad_rows_data() {
        let error = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "table", "columns": [100], "row_template": ["a", "b"],
                      "rows": "{{items}}" }
                ] }
            }"#,
        )
        .expect_err("too many columns");
        assert!(error.to_string().contains("row_template"), "{error}");

        let layout = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "table", "columns": [100], "row_template": ["{{name}}"],
                      "rows": "{{items}}" }
                ] }
            }"#,
        )
        .expect("row template");
        assert!(
            layout
                .validate_data(&serde_json::json!({ "items": [1, 2] }))
                .is_err(),
            "row_template 的 rows 必须是对象数组"
        );
    }

    #[test]
    fn raw_control_events_translate_to_layout_events() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "button", "name": "go", "text": "Go" },
                    { "type": "check_box", "name": "check", "value": true },
                    { "type": "switch", "name": "switch", "value": false },
                    { "type": "radio_button", "name": "radio", "group": "g", "index": 3, "value": false },
                    { "type": "numeric_slide_rail", "name": "slide",
                      "minimum": 0, "maximum": 10, "value": 4 }
                ] }
            }"#,
        )
        .expect("control events");
        layout.host_size = (400.0, 300.0);
        panel_view(&mut layout, &serde_json::json!({}));
        layout.state.events.clear();
        layout.translate_control_event(&AppEvent::RegionClicked("go".to_owned()));
        layout.translate_control_event(&AppEvent::CheckBoxChanged {
            name: "check".to_owned(),
            value: false,
        });
        layout.translate_control_event(&AppEvent::SwitchChanged {
            name: "switch".to_owned(),
            value: true,
        });
        layout.translate_control_event(&AppEvent::RadioButtonChanged {
            name: "radio".to_owned(),
            group: "g".to_owned(),
            value: true,
        });
        layout.translate_control_event(&AppEvent::SlideRailChanged {
            name: "slide".to_owned(),
            value: 7,
        });
        let events = &layout.state.events;
        assert!(events.contains(&LayoutEvent::ButtonClicked {
            name: "go".to_owned()
        }));
        assert!(events.contains(&LayoutEvent::CheckBoxChanged {
            name: "check".to_owned(),
            value: false
        }));
        assert!(events.contains(&LayoutEvent::SwitchChanged {
            name: "switch".to_owned(),
            value: true
        }));
        assert!(events.contains(&LayoutEvent::RadioButtonChanged {
            name: "radio".to_owned(),
            group: "g".to_owned(),
            index: 3,
            value: true
        }));
        assert!(events.contains(&LayoutEvent::NumericSlideRailChanged {
            name: "slide".to_owned(),
            value: 7
        }));
    }

    #[test]
    fn numeric_slide_rail_keyboard_step_emits_new_value() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "numeric_slide_rail", "name": "slide",
                      "minimum": 0, "maximum": 10, "value": 4 }
                ] }
            }"#,
        )
        .expect("slide rail");
        layout.host_size = (400.0, 200.0);
        panel_view(&mut layout, &serde_json::json!({}));
        let entry = layout.state.focus_order[0].clone();
        layout.state.events.clear();
        layout.step_control(&entry, 3);
        assert!(
            layout
                .state
                .events
                .contains(&LayoutEvent::NumericSlideRailChanged {
                    name: "slide".to_owned(),
                    value: 7
                })
        );
    }

    #[test]
    fn numeric_slide_rail_maximum_can_bind_data() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "numeric_slide_rail", "name": "slide",
                      "minimum": 1, "maximum": "{{pages}}", "value": "{{page}}" }
                ] }
            }"#,
        )
        .expect("slide rail");
        layout.host_size = (400.0, 200.0);
        panel_view(&mut layout, &serde_json::json!({ "pages": 7, "page": 3 }));
        let entry = layout.state.focus_order[0].clone();
        layout.state.events.clear();
        // 键盘加一大步：最大值取数据里的 7，而不是缺省 100。
        layout.step_control(&entry, 10);
        assert!(
            layout
                .state
                .events
                .contains(&LayoutEvent::NumericSlideRailChanged {
                    name: "slide".to_owned(),
                    value: 7
                })
        );
    }

    #[test]
    fn custom_node_region_clicks_report_as_buttons() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "children": [ { "type": "custom", "name": "icon" } ] }
            }"#,
        )
        .expect("custom node");
        layout.host_size = (400.0, 200.0);
        panel_view(&mut layout, &serde_json::json!({}));
        layout.state.events.clear();
        layout.translate_control_event(&AppEvent::RegionClicked("icon".to_owned()));
        assert!(layout.state.events.contains(&LayoutEvent::ButtonClicked {
            name: "icon".to_owned()
        }));
    }

    #[test]
    fn disabled_button_and_button_slide_rail_skip_focus() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "button", "name": "go", "text": "Go", "enabled": false },
                    { "type": "button_slide_rail", "name": "nav",
                      "list": ["甲", "乙"], "enabled": false }
                ] }
            }"#,
        )
        .expect("disabled controls");
        layout.host_size = (400.0, 200.0);
        let document = panel_view(&mut layout, &serde_json::json!({}));
        assert!(
            layout
                .state
                .focus_order
                .iter()
                .all(|entry| entry.name != "go" && entry.name != "nav")
        );
        assert!(
            document
                .regions
                .iter()
                .find(|region| region.name == "go")
                .is_some_and(|region| region.handlers.iter().any(|(event, _)| event == "disabled"))
        );
        assert!(
            document
                .regions
                .iter()
                .filter(|region| region.name.starts_with("nav.button_slide_rail."))
                .all(|region| region.handlers.iter().any(|(event, _)| event == "disabled"))
        );
    }

    #[test]
    fn focus_and_scroll_api_work() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "scrollable_page", "name": "page", "height": 120, "children": [
                        { "type": "text_edit", "name": "input", "text": "a" },
                        { "type": "spacer", "height": 400 }
                    ] }
                ] }
            }"#,
        )
        .expect("focus scroll");
        layout.host_size = (400.0, 200.0);
        panel_view(&mut layout, &serde_json::json!({}));
        assert!(layout.focus("input"));
        assert_eq!(layout.state.focused_text.as_deref(), Some("input"));
        assert_eq!(layout.scroll_offset("page"), Some(0.0));
        assert!(layout.set_scroll_offset("page", 30.0));
        assert_eq!(layout.scroll_offset("page"), Some(30.0));
        assert!(layout.scroll_by("page", -10.0));
        assert_eq!(layout.scroll_offset("page"), Some(20.0));
    }

    #[test]
    fn clear_text_selection_collapses_the_selection_without_changing_text() {
        let mut layout = AppLayout::parse(
            r#"{ "page": { "children": [
                { "type": "text_edit", "name": "input", "text": "hello" }
            ] } }"#,
        )
        .expect("text edit");
        layout.host_size = (400.0, 200.0);
        panel_view(&mut layout, &serde_json::json!({}));
        assert!(layout.select_all_text("input"));
        {
            let state = &layout.state.text_edits["input"];
            assert!(state.editor.borrow().cursor().has_selection());
        }
        assert!(layout.clear_text_selection("input"));
        assert_eq!(layout.text("input").as_deref(), Some("hello"));
        {
            let state = &layout.state.text_edits["input"];
            let cursor = state.editor.borrow().cursor();
            assert!(!cursor.has_selection());
            assert_eq!(cursor.selection().end, 5);
        }
        assert!(!layout.clear_text_selection("missing"));
    }

    #[test]
    fn text_button_style_fields_apply_theme_tokens_and_selected_binding() {
        let mut layout = AppLayout::parse(
            r##"{
                "page": { "children": [
                    {
                        "type": "text_button",
                        "name": "styled",
                        "text": "AB",
                        "font_size": 15,
                        "background": "surface_alt",
                        "hover_background": "border",
                        "text_color": "text",
                        "selected": "{{selected}}",
                        "selected_background": "accent",
                        "selected_text_color": "accent_text"
                    }
                ] }
            }"##,
        )
        .expect("styled button");
        let theme = Theme::default();

        let normal = build_document_with_data(
            &mut layout,
            &serde_json::json!({ "selected": false }),
            320.0,
            200.0,
        );
        let normal_text = normal
            .elements
            .iter()
            .find_map(|element| match element {
                cloud_ui_render::Element::Text {
                    text, size, color, ..
                } if text == "AB" => Some((*size, *color)),
                _ => None,
            })
            .expect("按钮文字");
        assert_eq!(normal_text, (15.0, theme.text));
        assert!(normal.elements.iter().any(|element| matches!(
            element,
            cloud_ui_render::Element::Rect { color, .. } if *color == theme.surface_alt
        )));

        let selected = build_document_with_data(
            &mut layout,
            &serde_json::json!({ "selected": true }),
            320.0,
            200.0,
        );
        let selected_text = selected
            .elements
            .iter()
            .find_map(|element| match element {
                cloud_ui_render::Element::Text { text, color, .. } if text == "AB" => Some(*color),
                _ => None,
            })
            .expect("按钮文字");
        assert_eq!(selected_text, theme.accent_text);
        assert!(selected.elements.iter().any(|element| matches!(
            element,
            cloud_ui_render::Element::Rect { color, .. } if *color == theme.accent
        )));
        assert!(
            layout
                .validate_data(&serde_json::json!({}))
                .expect_err("selected 缺绑定")
                .iter()
                .any(|error| error.path == "selected")
        );
    }

    #[test]
    fn label_style_fields_accept_bindings_and_validate_color_values() {
        let mut layout = AppLayout::parse(
            r##"{
                "page": { "children": [
                    {
                        "type": "label",
                        "text": "绑定标签",
                        "color": "{{tone}}",
                        "size": "{{font_size}}",
                        "font_family": "{{family}}"
                    }
                ] }
            }"##,
        )
        .expect("bound label");
        let theme = Theme::default();
        let document = build_document_with_data(
            &mut layout,
            &serde_json::json!({
                "tone": "accent",
                "font_size": 18,
                "family": "Segoe UI"
            }),
            320.0,
            200.0,
        );
        let (color, size, family) = document
            .elements
            .iter()
            .find_map(|element| match element {
                cloud_ui_render::Element::Text {
                    text,
                    color,
                    size,
                    family,
                    ..
                } if text == "绑定标签" => Some((*color, *size, family.clone())),
                _ => None,
            })
            .expect("标签");
        assert_eq!(color, theme.accent);
        assert_eq!(size, 18.0);
        assert_eq!(family.as_deref(), Some("Segoe UI"));
        assert!(
            layout
                .validate_data(&serde_json::json!({
                    "tone": "not-a-color",
                    "font_size": 18,
                    "family": "Segoe UI"
                }))
                .is_err()
        );
        assert!(
            layout
                .validate_data(&serde_json::json!({
                    "tone": "accent",
                    "font_size": "18",
                    "family": "Segoe UI"
                }))
                .is_err()
        );
    }

    #[test]
    fn button_slide_rail_exposes_layout_fields_and_bound_text_size() {
        let mut layout = AppLayout::parse(
            r##"{
                "page": { "children": [
                    {
                        "type": "button_slide_rail",
                        "name": "nav",
                        "list": ["甲", "乙"],
                        "selected": 1,
                        "padding": 3,
                        "gap": 2,
                        "radius": 4,
                        "thumb_inset": 1,
                        "text_size": "{{tab_size}}",
                        "width": "100%",
                        "height": 30
                    }
                ] }
            }"##,
        )
        .expect("rail");
        let document = build_document_with_data(
            &mut layout,
            &serde_json::json!({ "tab_size": 12 }),
            320.0,
            200.0,
        );
        let sizes: Vec<f32> = document
            .elements
            .iter()
            .filter_map(|element| match element {
                cloud_ui_render::Element::Text { text, size, .. }
                    if text == "甲" || text == "乙" =>
                {
                    Some(*size)
                }
                _ => None,
            })
            .collect();
        assert_eq!(sizes, vec![12.0, 12.0]);
        assert!(
            layout
                .validate_data(&serde_json::json!({}))
                .expect_err("缺 tab_size")
                .iter()
                .any(|error| error.path == "tab_size")
        );
    }

    #[test]
    fn tile_grid_binds_items_builds_regions_and_emits_pointer_events() {
        let mut layout = AppLayout::parse(
            r##"{
                "page": { "children": [
                    {
                        "type": "tile_grid",
                        "name": "grid",
                        "items": "{{tiles}}",
                        "grid_width": "{{width}}",
                        "grid_height": 100,
                        "tile_size": 10,
                        "padding": 4
                    }
                ] }
            }"##,
        )
        .expect("tile grid");
        let data = serde_json::json!({
            "width": 100,
            "tiles": [
                { "text": "┌", "x": 0, "y": 0, "slot": "item_number" },
                { "text": "无", "x": 20, "y": 10, "kind": "control", "selected": true }
            ]
        });
        let document = build_document_with_data(&mut layout, &data, 320.0, 200.0);
        let names: Vec<&str> = document
            .regions
            .iter()
            .map(|region| region.name.as_str())
            .filter(|name| name.starts_with("grid.tile_grid."))
            .collect();
        assert_eq!(names, ["grid.tile_grid.0", "grid.tile_grid.1"]);
        let geometry = layout.state.tile_grids["grid"].geometry.clone();
        let first = geometry.borrow()[0];
        let second = geometry.borrow()[1];

        layout.translate_control_event(&AppEvent::RegionClicked("grid.tile_grid.1".to_owned()));
        assert_eq!(
            layout.take_events(),
            vec![LayoutEvent::TileGridClicked {
                name: "grid".to_owned(),
                index: 1
            }]
        );

        let inside_first = AppEvent::MouseMoved {
            x: first.x + 1.0,
            y: first.y + 1.0,
        };
        layout.handle_tile_grid_pointer(&inside_first, (0.0, 0.0));
        assert_eq!(
            layout.take_events(),
            vec![LayoutEvent::TileGridHovered {
                name: "grid".to_owned(),
                index: Some(0)
            }]
        );
        layout.handle_tile_grid_pointer(&inside_first, (0.0, 0.0));
        assert!(layout.take_events().is_empty(), "同一格不重复发悬停事件");

        let outside = AppEvent::MouseMoved { x: 500.0, y: 500.0 };
        layout.handle_tile_grid_pointer(&outside, (0.0, 0.0));
        assert_eq!(
            layout.take_events(),
            vec![LayoutEvent::TileGridHovered {
                name: "grid".to_owned(),
                index: None
            }]
        );

        let right_click = AppEvent::MouseButton {
            button: MouseButton::Right,
            pressed: false,
            x: second.x + 1.0,
            y: second.y + 1.0,
        };
        assert!(layout.handle_tile_grid_secondary(&right_click, (0.0, 0.0)));
        assert_eq!(
            layout.take_events(),
            vec![LayoutEvent::TileGridSecondaryClicked {
                name: "grid".to_owned(),
                index: 1
            }]
        );
        let right_outside = AppEvent::MouseButton {
            button: MouseButton::Right,
            pressed: false,
            x: 500.0,
            y: 500.0,
        };
        assert!(!layout.handle_tile_grid_secondary(&right_outside, (0.0, 0.0)));
        assert!(layout.take_events().is_empty());

        layout.handle_tile_grid_pointer(&inside_first, (0.0, 0.0));
        let _ = layout.take_events();
        layout.handle_tile_grid_pointer(&AppEvent::MouseLeft, (0.0, 0.0));
        assert_eq!(
            layout.take_events(),
            vec![LayoutEvent::TileGridHovered {
                name: "grid".to_owned(),
                index: None
            }]
        );

        assert!(
            layout
                .validate_data(&serde_json::json!({
                    "width": 100,
                    "tiles": [{ "text": "A", "x": 0, "y": 0, "slot": "bogus" }]
                }))
                .is_err()
        );
    }

    #[test]
    fn loading_bar_json_progress_draws_track_and_clamped_thumb() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": {
                    "scroll": false,
                    "layout": { "direction": "column", "gap": 0 },
                    "children": [
                        { "type": "loading_bar", "value": 50, "width": 200, "height": 8 },
                        { "type": "loading_bar", "style": "progress", "value": 150, "width": 200 }
                    ]
                }
            }"#,
        )
        .expect("loading_bar");
        let document = build_document(&mut layout, 400.0, 120.0);
        let bars: Vec<_> = document
            .elements
            .iter()
            .filter_map(|element| match element {
                cloud_ui_render::Element::Rect {
                    x,
                    y,
                    width,
                    height,
                    radius,
                    color,
                } if *color == cloud_ui_render::SCROLLBAR_TRACK_COLOR
                    || *color == cloud_ui_render::SCROLLBAR_THUMB_COLOR =>
                {
                    Some((*x, *y, *width, *height, *radius, *color))
                }
                _ => None,
            })
            .collect();
        assert_eq!(bars.len(), 4, "两根加载条各画轨道与滑块");
        // 缺省标题栏高 36 点，根页面从标题栏下方开始排布。
        assert_eq!(
            bars[0],
            (
                0.0,
                36.0,
                200.0,
                8.0,
                4.0,
                cloud_ui_render::SCROLLBAR_TRACK_COLOR
            )
        );
        assert_eq!(
            bars[1],
            (
                0.0,
                36.0,
                100.0,
                8.0,
                4.0,
                cloud_ui_render::SCROLLBAR_THUMB_COLOR
            )
        );
        assert_eq!(
            bars[2],
            (
                0.0,
                44.0,
                200.0,
                6.0,
                3.0,
                cloud_ui_render::SCROLLBAR_TRACK_COLOR
            )
        );
        assert_eq!(
            bars[3],
            (
                0.0,
                44.0,
                200.0,
                6.0,
                3.0,
                cloud_ui_render::SCROLLBAR_THUMB_COLOR
            ),
            "150 自动按 100 处理"
        );
        assert!(!document.animating);
        assert!(
            document
                .regions
                .iter()
                .all(|region| region.name.starts_with("window.")),
            "静态控件不产生命中区域：{:?}",
            document
                .regions
                .iter()
                .map(|region| region.name.as_str())
                .collect::<Vec<_>>()
        );
        assert!(
            layout.state.focus_order.is_empty(),
            "静态控件不进入焦点顺序"
        );
    }

    #[test]
    fn loading_bar_bounce_animates_until_full_and_binds_style_and_value() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": {
                    "scroll": false,
                    "layout": { "direction": "column", "gap": 4 },
                    "children": [
                        { "type": "loading_bar", "style": "bounce", "value": 40, "width": 200 },
                        { "type": "loading_bar", "style": "bounce", "value": 100, "width": 200 }
                    ]
                }
            }"#,
        )
        .expect("bounce");
        let document = build_document(&mut layout, 400.0, 120.0);
        assert!(document.animating, "未完成的 bounce 要持续重绘");
        let thumbs: Vec<_> = document
            .elements
            .iter()
            .filter_map(|element| match element {
                cloud_ui_render::Element::Rect {
                    x, width, color, ..
                } if *color == cloud_ui_render::SCROLLBAR_THUMB_COLOR => Some((*x, *width)),
                _ => None,
            })
            .collect();
        assert_eq!(thumbs.len(), 2);
        assert!((thumbs[0].1 - 50.0).abs() < 0.001, "固定 1/4 轨道宽");
        assert!(
            thumbs[0].0 >= 0.0 && thumbs[0].0 <= 150.0 + 0.001,
            "滑块在轨道行程内：{}",
            thumbs[0].0
        );
        assert_eq!(thumbs[1], (0.0, 200.0), "100 时停成满条");

        let mut bound = AppLayout::parse(
            r#"{
                "page": {
                    "scroll": false,
                    "children": [{
                        "type": "loading_bar",
                        "style": "{{mode}}",
                        "value": "{{progress}}",
                        "width": 100
                    }]
                }
            }"#,
        )
        .expect("绑定");
        assert!(
            bound
                .validate_data(&serde_json::json!({ "mode": "bounce", "progress": 120 }))
                .is_ok()
        );
        let errors = bound
            .validate_data(&serde_json::json!({ "mode": "spin", "progress": 10 }))
            .expect_err("非法 style 绑定要报错");
        assert!(
            errors
                .iter()
                .any(|error| error.path == "mode" && error.expected.contains("loading_bar style"))
        );
        let document = build_document_with_data(
            &mut bound,
            &serde_json::json!({ "mode": "bounce", "progress": 120 }),
            300.0,
            80.0,
        );
        assert!(!document.animating, "绑定值 120 夹到 100");
        let thumb = document
            .elements
            .iter()
            .find_map(|element| match element {
                cloud_ui_render::Element::Rect {
                    x, width, color, ..
                } if *color == cloud_ui_render::SCROLLBAR_THUMB_COLOR => Some((*x, *width)),
                _ => None,
            })
            .expect("滑块");
        assert_eq!(thumb, (0.0, 100.0), "满条");

        let document = build_document_with_data(
            &mut bound,
            &serde_json::json!({ "mode": "progress", "progress": 25 }),
            300.0,
            80.0,
        );
        assert!(!document.animating);
        let thumb = document
            .elements
            .iter()
            .find_map(|element| match element {
                cloud_ui_render::Element::Rect {
                    x, width, color, ..
                } if *color == cloud_ui_render::SCROLLBAR_THUMB_COLOR => Some((*x, *width)),
                _ => None,
            })
            .expect("滑块");
        assert_eq!(thumb, (0.0, 25.0));
    }

    #[test]
    fn loading_bar_rejects_invalid_fields_and_allows_static_row_template() {
        for (json, expected) in [
            (
                r#"{ "page": { "children": [{ "type": "loading_bar", "style": "spin" }] } }"#,
                "progress / bounce",
            ),
            (
                r#"{ "page": { "children": [{ "type": "loading_bar", "value": -1 }] } }"#,
                "非负整数",
            ),
            (
                r#"{ "page": { "children": [{ "type": "loading_bar", "value": 1.5 }] } }"#,
                "非负整数",
            ),
            (
                r#"{ "page": { "children": [{ "type": "loading_bar", "name": "bar" }] } }"#,
                "不支持字段 name",
            ),
        ] {
            let error = AppLayout::parse(json).expect_err("非法加载条字段");
            assert!(error.to_string().contains(expected), "{error}");
        }

        AppLayout::parse_with_sources(
            r#"{
                "page": { "scroll": false, "children": [{
                    "type": "list_box",
                    "name": "list",
                    "height": 80,
                    "items": [{ "title": "下载中" }],
                    "subpage": "row.json"
                }] }
            }"#,
            &[(
                "row.json",
                r#"{
                    "page": {
                        "layout": { "direction": "column", "gap": 4 },
                        "children": [
                            { "type": "label", "text": "{{title}}" },
                            { "type": "loading_bar", "value": 40, "width": 80 }
                        ]
                    }
                }"#,
            )],
        )
        .expect("静态行模板允许 loading_bar");
    }

    #[test]
    fn blur_clears_text_and_control_focus() {
        let mut layout = AppLayout::parse(
            r#"{
                "page": { "children": [
                    { "type": "text_edit", "name": "input", "text": "abc" },
                    { "type": "text_button", "name": "go", "text": "确定" }
                ] }
            }"#,
        )
        .expect("focus layout");
        layout.host_size = (320.0, 200.0);
        panel_view(&mut layout, &serde_json::json!({}));
        assert!(layout.focus("input"));
        let _ = layout.take_events();
        layout.blur();
        assert_eq!(layout.state.focused_text, None);
        assert_eq!(
            layout.take_events(),
            vec![LayoutEvent::TextFocusChanged {
                name: "input".to_owned(),
                focused: false
            }]
        );

        assert!(layout.focus("go"));
        let _ = layout.take_events();
        layout.blur();
        assert_eq!(layout.state.focused_control, None);
        assert_eq!(
            layout.take_events(),
            vec![LayoutEvent::FocusChanged {
                name: "go".to_owned(),
                focused: false
            }]
        );
    }
}
