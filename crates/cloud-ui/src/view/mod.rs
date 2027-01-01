//! 无 Lua 的 view / widget / 布局构建层。
//!
//! 这是独立 exe 的“应用 UI”入口：用 `View` 搭一棵简单的控件树，`build` 时先走
//! [`cloud_ui_core`] 的 measure-arrange，再转成 [`cloud_ui_render::Document`]。
//! 调用方也可以自己搭 [`PageTree`] 直接交给布局核心，两者共用同一个布局核心与渲染器。
//!
//! ```ignore
//! let mut view = View::new(width, height);
//! view.column(StackStyle::default(), |ui| {
//!     ui.label("标题", LabelStyle::title());
//!     ui.button("ok", "确定", ButtonStyle::default());
//! });
//! let document = view.build(|text, slot, size| painter.measure_text(text, slot, size));
//! ```

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::thread::LocalKey;
use std::time::{Duration, Instant};

use cloud_ui_core::{
    Align, Axis, Constraints, Edges, GridTrack, Justify, LayoutResult, LayoutSpec, Measure, Node,
    NodeId, NodeKind, PageTree, Position, Rect, Size, SizeSpec, layout,
};
use cloud_ui_render::{
    CONTROL_RADIUS, Color, Document, Element, FontSlot, HitRect, HitShape, ListBox, PathCommand,
    Pixmap, Region, ScrollAxis, ScrollHandle, ScrollTarget, StaticImage, WindowGlyph,
};
use cloud_ui_text::TextType;

mod active_panel;
mod basket;
mod button_slide_rail;
mod calendar;
mod combo;
mod list_box;
mod loading_bar;
mod quick_color_box;
mod quick_font_box;
mod scrollable_page;
mod self_drawing_panel;
mod shaper;
pub mod text_edit;
mod text_list;
mod theme;
mod tile_grid;
mod title_bar;

pub use active_panel::{
    ActivePanelStyle, COLLAPSE_BUTTON, COLLAPSED_HEIGHT, COLLAPSED_RADIUS, COLLAPSED_WIDTH,
    DRAG_THRESHOLD, HEADER_HEIGHT, RESIZE_BORDER, RESIZE_CORNER,
};
pub use basket::{BasketFont, BasketFontStyle, BasketStyle};
pub use button_slide_rail::ButtonSlideRailStyle;
pub use calendar::{
    CalendarBox, CalendarDate, CalendarStyle, Weekday, format_date_iso, format_month_zh,
    format_year_zh,
};
pub use combo::{ComboBox, ComboBoxStyle};
pub(crate) use list_box::PrebuiltRow;
pub use list_box::{ListBoxState, ListBoxStyle, ListItem};
pub use loading_bar::LoadingBarStyle;
pub use quick_color_box::{QuickColorBox, Rgba};
pub use quick_font_box::{FontSelection, QuickFontBox};
pub use scrollable_page::{ScrollablePageMetrics, ScrollablePageState, ScrollablePageStyle};
pub use self_drawing_panel::{
    SelfDrawingPanelContext, SelfDrawingPanelStyle, SelfDrawingPanelStyledText,
    SelfDrawingPanelText,
};
pub use shaper::{MeasureShaper, PainterShaper, TextShaper};
pub use text_edit::{TextAccessibility, TextEditStyle};
pub use text_list::TextListState;
pub use theme::Theme;
pub(crate) use tile_grid::TileGridGeometry;
pub use tile_grid::{TileGridStyle, TileItem, TileKind, TileSlot};
pub use title_bar::{
    CLOSE_ACTION, IconButtonStyle, MAXIMIZE_ACTION, MINIMIZE_ACTION, TitleBarButtons,
    TitleBarIcons, TitleBarStyle,
};

/// 标签样式。
#[derive(Debug, Clone)]
pub struct LabelStyle {
    pub size: f32,
    pub slot: FontSlot,
    pub color: Color,
    /// 字族覆盖；`None` = 跟随 `slot`。
    pub family: Option<String>,
    /// 字重 100–900。
    pub weight: u16,
    /// 是否斜体。
    pub italic: bool,
}

impl Default for LabelStyle {
    fn default() -> Self {
        Self {
            size: 16.0,
            slot: FontSlot::Candidate,
            color: Color::rgb(236, 236, 242),
            family: None,
            weight: 400,
            italic: false,
        }
    }
}

impl LabelStyle {
    /// 标题用：大一号、亮一点。
    pub fn title() -> Self {
        Self {
            size: 26.0,
            ..Self::default()
        }
    }

    /// 次要说明用。
    pub fn muted() -> Self {
        Self {
            size: 13.0,
            color: Color::rgb(150, 150, 162),
            ..Self::default()
        }
    }
}

/// 文本块样式：多行、单一颜色、行距可调；`auto_text_wrapping` 为真时按控件宽度折行。
#[derive(Debug, Clone)]
pub struct TextBlockStyle {
    pub size: f32,
    pub slot: FontSlot,
    /// 字族覆盖；`None` 用 `slot` 的默认字族。
    pub family: Option<String>,
    /// 字重（100–900）。
    pub weight: u16,
    /// 是否斜体。
    pub italic: bool,
    pub color: Color,
    /// 行与行之间额外留多少（点，可为负）。
    pub line_spacing: f32,
    /// 按控件可用宽度自动换行；`false` 时只按文本里的 `\n` 分行。
    pub auto_text_wrapping: bool,
    /// 最多显示几行；`0` 表示不限。
    pub max_lines: usize,
    /// 超过 `max_lines` 时最后一行是否补「…」。
    pub ellipsis: bool,
}

impl Default for TextBlockStyle {
    fn default() -> Self {
        Self {
            size: 14.0,
            slot: FontSlot::Candidate,
            family: None,
            weight: 400,
            italic: false,
            color: Color::rgb(236, 236, 242),
            line_spacing: 2.0,
            auto_text_wrapping: false,
            max_lines: 0,
            ellipsis: true,
        }
    }
}

impl TextBlockStyle {
    /// 次要说明用：小一号、灰一点。
    pub fn muted() -> Self {
        Self {
            size: 13.0,
            color: Color::rgb(150, 150, 162),
            ..Self::default()
        }
    }
}

/// 按钮样式。
#[derive(Debug, Clone)]
pub struct ButtonStyle {
    pub size: f32,
    pub slot: FontSlot,
    pub color: Color,
    /// 悬停时的文字色。
    pub hover_color: Color,
    pub background: Color,
    /// 悬停时的填充色。
    pub hover_background: Color,
    /// 边框色；`a == 0` 时不画边框。
    pub border_color: Color,
    /// 悬停时的边框色。
    pub hover_border_color: Color,
    pub radius: f32,
    /// 文字左右各留多少点。
    pub padding_x: f32,
    /// 按钮高度（点）。
    pub height: f32,
    /// 是否可点击；`false` 时颜色转灰并屏蔽鼠标 / 键盘。
    pub enabled: bool,
}

impl Default for ButtonStyle {
    fn default() -> Self {
        Self {
            size: 14.0,
            slot: FontSlot::Candidate,
            color: Color::rgb(255, 255, 255),
            hover_color: Color::rgb(255, 255, 255),
            background: Color::rgb(48, 108, 220),
            hover_background: Color::rgb(48, 108, 220),
            border_color: Color::rgba(0, 0, 0, 0),
            hover_border_color: Color::rgba(0, 0, 0, 0),
            radius: CONTROL_RADIUS,
            padding_x: 16.0,
            height: 34.0,
            enabled: true,
        }
    }
}

/// 单选按钮样式：一个圆形的可点击控件。
///
/// 同一个 `group` 里最多只有一个 `value == true`（由应用在收到
/// [`AppEvent::RadioButtonChanged`](crate::AppEvent::RadioButtonChanged) 后把同组其他按钮置 false）。
#[derive(Debug, Clone)]
pub struct RadioButtonStyle {
    /// 分组名；同一组里互斥。
    pub group: String,

    /// 序号：同一个 `group` 里必须唯一；`View::radio_group_get_value` 返回选中的那个。
    pub index: u64,

    /// 当前是否选中；`true` 时画内部填充圆。
    pub value: bool,

    /// 是否可交互；`false` 时不响应点击，外观转灰。
    pub enabled: bool,

    /// 边框与填充色。
    pub fore_color: Color,

    /// 圆形区域的底色。
    pub back_color: Color,

    /// 圆形边框的直径（点），缺省 28。
    pub diameter: f32,
}

impl Default for RadioButtonStyle {
    fn default() -> Self {
        Self {
            group: String::new(),
            index: 0,
            value: false,
            enabled: true,
            fore_color: Color::rgb(48, 108, 220),
            back_color: Color::rgb(32, 32, 40),
            diameter: 18.0,
        }
    }
}

/// 复选框样式：一个连续曲率圆角矩形的可点击控件。
///
/// 边框、圆角半径、对勾线宽都按**物理像素**解释，`View::set_dpi` 负责换算成点。
#[derive(Debug, Clone)]
pub struct CheckBoxStyle {
    /// 当前是否选中；`true` 时画填充与对勾，`false` 时只留边框。
    pub value: bool,

    /// 是否可交互；`false` 时不响应点击，外观转灰。
    pub enabled: bool,

    /// 边框与填充色。
    pub fore_color: Color,

    /// 未选中时内部空白区域的颜色。
    pub back_color: Color,

    /// 内部两条直线的颜色。
    pub line_color: Color,

    /// 对勾线宽（物理像素），缺省 1。
    pub check_thickness: f32,

    /// 边框边长（物理像素），缺省 18。
    pub size: f32,

    /// 圆角半径（物理像素），缺省 8；采用连续曲率的超椭圆圆角。
    pub radius: f32,
}

impl Default for CheckBoxStyle {
    fn default() -> Self {
        Self {
            value: false,
            enabled: true,
            fore_color: Color::rgb(48, 108, 220),
            back_color: Color::rgb(32, 32, 40),
            line_color: Color::rgb(255, 255, 255),
            check_thickness: 1.0,
            size: 18.0,
            radius: 8.0,
        }
    }
}

/// 开关样式：胶囊型轨道 + 圆形滑块。
///
/// 宽高、边框、滑块内边距都按**物理像素**解释，`View::set_dpi` 负责换算成点。
#[derive(Debug, Clone)]
pub struct SwitchStyle {
    /// 当前是否打开；`true` 时轨道填充可见、滑块在右侧。
    pub value: bool,

    /// 是否可交互；`false` 时不响应点击，外观转灰。
    pub enabled: bool,

    /// 胶囊边框颜色。
    pub border_color: Color,

    /// 背景颜色：关闭时胶囊内部的空白处颜色。
    pub back_color: Color,

    /// 填充颜色：打开时胶囊内部的颜色；缺省与 `border_color` 一致。
    pub fill_color: Color,

    /// 打开时圆形滑块的颜色；缺省与 `back_color` 一致。
    pub on_slider_color: Color,

    /// 关闭时圆形滑块的颜色；缺省与 `border_color` 一致。
    pub off_slider_color: Color,

    /// 轨道高度（物理像素），缺省 18。
    pub height: f32,
}

impl SwitchStyle {
    /// 用边框色和背景色造一份样式，填充 / 两种滑块色按缺省规则跟随。
    pub fn new(border_color: Color, back_color: Color) -> Self {
        let mut style = Self {
            value: false,
            enabled: true,
            border_color,
            back_color,
            fill_color: border_color,
            on_slider_color: back_color,
            off_slider_color: border_color,
            height: 18.0,
        };
        style.sync_colors();
        style
    }

    /// 轨道宽度（物理像素）= 高度 × 2 + 2。
    pub fn width(&self) -> f32 {
        self.height.max(1.0) * 2.0 + 2.0
    }

    /// 把填充色 / 两种滑块色重新同步到边框色和背景色的缺省关系：
    /// 填充 = 边框，打开滑块 = 背景，关闭滑块 = 边框。
    pub fn sync_colors(&mut self) {
        self.fill_color = self.border_color;
        self.on_slider_color = self.back_color;
        self.off_slider_color = self.border_color;
    }
}

impl Default for SwitchStyle {
    fn default() -> Self {
        Self::new(Color::rgb(48, 108, 220), Color::rgb(32, 32, 40))
    }
}

/// 开关滑块直径比轨道高度小的物理像素数。
const SWITCH_THUMB_GAP: f32 = 6.0;

/// 数值滑轨的轨道高度（物理像素）。
const SLIDE_RAIL_TRACK_HEIGHT: f32 = 6.0;

/// 数值滑轨的滑块直径（物理像素）。
const SLIDE_RAIL_THUMB_SIZE: f32 = 18.0;

/// 禁用态数值滑轨的圆形滑块颜色（0xff888888）。
const DISABLED_SLIDE_RAIL_THUMB: Color = Color::rgb(0x88, 0x88, 0x88);

thread_local! {
    /// 正在拖拽的数值滑轨：(窗口句柄, 控件名) → 连续位置（0–1）。
    static NUMERIC_SLIDE_RAIL_DRAGS: RefCell<HashMap<(isize, String), f32>> = RefCell::new(HashMap::new());
}

/// 窗口壳拖拽数值滑轨时写入连续位置；`None` 表示结束拖拽，回到整数值位置。
pub(crate) fn set_numeric_slide_rail_drag(window: isize, name: &str, fraction: Option<f32>) {
    NUMERIC_SLIDE_RAIL_DRAGS.with(|drags| {
        let mut drags = drags.borrow_mut();
        let key = (window, name.to_owned());
        match fraction {
            Some(fraction) => {
                drags.insert(key, fraction.clamp(0.0, 1.0));
            }
            None => {
                drags.remove(&key);
            }
        }
    });
}

fn numeric_slide_rail_drag(name: &str) -> Option<f32> {
    let window = crate::current::get()?.hwnd.0 as isize;
    NUMERIC_SLIDE_RAIL_DRAGS.with(|drags| drags.borrow().get(&(window, name.to_owned())).copied())
}

/// 数值滑轨样式：底层胶囊滑槽 + 顶层圆形滑块。
///
/// 宽度、滑槽高度、滑块尺寸都按**物理像素**解释，`View::set_dpi` 负责换算成点。
#[derive(Debug, Clone)]
pub struct NumericSlideRailStyle {
    /// 当前值，夹在 `minimum..=maximum` 之间。
    pub value: i64,

    /// 最小值。
    pub minimum: i64,

    /// 最大值。
    pub maximum: i64,

    /// 是否可交互；`false` 时不响应拖动，外观转灰。
    pub enabled: bool,

    /// 滑槽宽度（物理像素），缺省 120。
    pub width: f32,

    /// 滑槽颜色。
    pub sliding_slot_color: Color,

    /// 滑块颜色。
    pub slider_color: Color,
}

impl Default for NumericSlideRailStyle {
    fn default() -> Self {
        Self {
            value: 0,
            minimum: 0,
            maximum: 100,
            enabled: true,
            width: 120.0,
            sliding_slot_color: Color::rgb(58, 58, 70),
            slider_color: Color::rgb(48, 108, 220),
        }
    }
}

/// 下拉式按钮的左右文字内边距（点）。
const DROP_DOWN_TEXT_PADDING: f32 = 12.0;

/// 下拉式按钮箭头距右边缘的留白（点）。
const DROP_DOWN_CHEVRON_RIGHT_PADDING: f32 = 12.0;

/// 下拉式按钮箭头单条直线的长度（点）。
const DROP_DOWN_CHEVRON_LENGTH: f32 = 7.5;

/// 下拉式按钮箭头与文字之间的留白（点）。
const DROP_DOWN_CHEVRON_GAP: f32 = 8.0;

/// 下拉式按钮样式：圆角矩形 + 标签 / windowless edit + 右侧箭头。
#[derive(Debug, Clone)]
pub struct DropDownButtonStyle {
    /// 文本内容；label 与 windowless edit 共用。
    pub text: String,

    /// `true` 显示 windowless edit，`false` 显示标签。
    pub editable: bool,

    /// 是否可点：`false` 时不产生命中区域，点击不会派 `DropDownButtonChanged`。
    pub enabled: bool,

    /// 箭头方向：`true` 为向上（／＼），`false` 为向下（＼／）。
    pub expanded: bool,

    /// 控件宽度（点），缺省 220。
    pub width: f32,

    /// 控件高度（点），缺省 32。
    pub height: f32,

    /// 圆角半径（点），缺省 6。
    pub radius: f32,

    /// 圆角矩形底色。
    pub background: Color,

    /// 文本颜色。
    pub text_color: Color,

    /// 箭头颜色。
    pub chevron_color: Color,

    /// 字号（点）。
    pub size: f32,
}

impl Default for DropDownButtonStyle {
    fn default() -> Self {
        Self {
            text: String::new(),
            editable: false,
            enabled: true,
            expanded: false,
            width: 220.0,
            height: 32.0,
            radius: CONTROL_RADIUS,
            background: Color::rgb(40, 40, 50),
            text_color: Color::rgb(236, 236, 242),
            chevron_color: Color::rgb(150, 150, 162),
            size: 14.0,
        }
    }
}

/// 连续曲率圆角的超椭圆指数：大于 2 时圆角在切点处曲率为 0，与直边平滑相接。
const SQUIRCLE_EXPONENT: f32 = 4.0;

/// 每个圆角采样的段数；18 物理像素下每段不到半个像素。
const SQUIRCLE_SEGMENTS: usize = 12;

/// 填充类动画（单选按钮的填充圆、复选框的填充块）的时长。
const FILL_ANIMATION: Duration = Duration::from_millis(80);

/// 按钮悬停 / 移出时颜色过渡的时长。
const HOVER_ANIMATION: Duration = Duration::from_millis(120);

/// 开关填充 / 滑块动画的时长。
const SWITCH_ANIMATION: Duration = Duration::from_millis(240);

/// 一个填充动画：`from` → `to`，0 = 空、1 = 满。
struct FillAnimation {
    value: bool,
    from: f32,
    to: f32,
    started: Instant,
    running: bool,
}

/// 开关动画：填充进度线性变化，滑块位置用 ease-out 产生阻尼感。
struct SwitchAnimation {
    value: bool,
    progress: f32,
    position: f32,
    from_progress: f32,
    to_progress: f32,
    from_position: f32,
    to_position: f32,
    started: Instant,
    running: bool,
}

thread_local! {
    static RADIO_ANIMATIONS: RefCell<HashMap<String, FillAnimation>> = RefCell::new(HashMap::new());
    static CHECK_ANIMATIONS: RefCell<HashMap<String, FillAnimation>> = RefCell::new(HashMap::new());
    static SWITCH_ANIMATIONS: RefCell<HashMap<String, SwitchAnimation>> = RefCell::new(HashMap::new());
    static HOVER_ANIMATIONS: RefCell<HashMap<String, FillAnimation>> = RefCell::new(HashMap::new());
    static FILL_ANIMATING: Cell<bool> = const { Cell::new(false) };
}

/// 算这个控件这一帧的悬停进度（0–1），并推进 / 结束动画。
pub(crate) fn hover_progress(name: &str, hovered: bool) -> f32 {
    fill_progress_with(&HOVER_ANIMATIONS, name, hovered, HOVER_ANIMATION)
}

/// 算这个 radio 这一帧的填充进度（0–1），并推进 / 结束动画。
fn radio_progress(name: &str, value: bool) -> f32 {
    fill_progress(&RADIO_ANIMATIONS, name, value)
}

/// 算这个复选框这一帧的填充进度（0–1），并推进 / 结束动画。
pub(crate) fn check_progress(name: &str, value: bool) -> f32 {
    fill_progress(&CHECK_ANIMATIONS, name, value)
}

fn fill_progress(
    map: &'static LocalKey<RefCell<HashMap<String, FillAnimation>>>,
    name: &str,
    value: bool,
) -> f32 {
    fill_progress_with(map, name, value, FILL_ANIMATION)
}

fn fill_progress_with(
    map: &'static LocalKey<RefCell<HashMap<String, FillAnimation>>>,
    name: &str,
    value: bool,
    duration: Duration,
) -> f32 {
    map.with(|animations| {
        let mut animations = animations.borrow_mut();
        let now = Instant::now();
        let animation = animations
            .entry(name.to_owned())
            .or_insert_with(|| FillAnimation {
                value,
                from: if value { 1.0 } else { 0.0 },
                to: if value { 1.0 } else { 0.0 },
                started: now,
                running: false,
            });
        if animation.value != value {
            animation.value = value;
            animation.from = fill_current(animation, now, duration);
            animation.to = if value { 1.0 } else { 0.0 };
            animation.started = now;
            animation.running = true;
        }
        let progress = fill_current(animation, now, duration);
        if animation.running {
            if progress == animation.to {
                animation.running = false;
            } else {
                FILL_ANIMATING.with(|flag| flag.set(true));
            }
        }
        progress
    })
}

fn fill_current(animation: &FillAnimation, now: Instant, duration: Duration) -> f32 {
    if !animation.running {
        return animation.to;
    }
    let elapsed = now.duration_since(animation.started).as_secs_f32();
    let t = (elapsed / duration.as_secs_f32()).min(1.0);
    if t >= 1.0 {
        return animation.to;
    }
    animation.from + (animation.to - animation.from) * t
}

/// 算这个开关这一帧的填充进度和滑块位置（都是 0–1），并推进 / 结束动画。
///
/// 填充进度线性变化；滑块位置走 ease-out，两个方向都从初速逐渐减速到 0。
fn switch_progress(name: &str, value: bool) -> (f32, f32) {
    SWITCH_ANIMATIONS.with(|animations| {
        let mut animations = animations.borrow_mut();
        let now = Instant::now();
        let target = if value { 1.0 } else { 0.0 };
        let animation = animations
            .entry(name.to_owned())
            .or_insert_with(|| SwitchAnimation {
                value,
                progress: target,
                position: target,
                from_progress: target,
                to_progress: target,
                from_position: target,
                to_position: target,
                started: now,
                running: false,
            });
        if animation.value != value {
            animation.value = value;
            animation.from_progress = animation.progress;
            animation.from_position = animation.position;
            animation.to_progress = target;
            animation.to_position = target;
            animation.started = now;
            animation.running = true;
        }
        if animation.running {
            let elapsed = now.duration_since(animation.started).as_secs_f32();
            let t = (elapsed / SWITCH_ANIMATION.as_secs_f32()).min(1.0);
            if t >= 1.0 {
                animation.progress = animation.to_progress;
                animation.position = animation.to_position;
                animation.running = false;
            } else {
                animation.progress =
                    animation.from_progress + (animation.to_progress - animation.from_progress) * t;
                animation.position = animation.from_position
                    + (animation.to_position - animation.from_position) * ease_out(t);
                FILL_ANIMATING.with(|flag| flag.set(true));
            }
        }
        (animation.progress, animation.position)
    })
}

/// 三次 ease-out：t=0 时速度最大，t=1 时速度为 0。
fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// 列 / 行容器的间距与内边距。
#[derive(Debug, Clone, Copy, Default)]
pub struct StackStyle {
    pub gap: f32,
    pub padding: Edges,
}

impl StackStyle {
    pub fn gap(gap: f32) -> Self {
        Self {
            gap,
            padding: Edges::default(),
        }
    }

    pub fn padded(gap: f32, padding: f32) -> Self {
        Self {
            gap,
            padding: Edges::all(padding),
        }
    }
}

/// 面板（有背景的容器）样式。
#[derive(Debug, Clone, Copy)]
pub struct PanelStyle {
    pub background: Color,
    pub radius: f32,
    pub padding: Edges,

    /// 边框宽度（物理像素，正数至少 1px，不随 DPI 缩放）；0 = 不画边框。
    pub border_width: f32,

    /// 边框颜色；`border_width > 0` 时生效。
    pub border_color: Color,
}
impl Default for PanelStyle {
    fn default() -> Self {
        Self {
            background: Color::rgb(32, 32, 40),
            radius: CONTROL_RADIUS,
            padding: Edges::all(16.0),
            border_width: 0.0,
            border_color: Color::rgba(0, 0, 0, 0),
        }
    }
}

/// 网格容器样式：列 / 行轨道、间距与内边距。
///
/// 子项用 `set_grid_column` / `set_grid_row` / `set_column_span` / `set_row_span` 指定位置；
/// 不指定时按行优先自动流。`gap` 同时给行、列间距，`row_gap` / `column_gap` 可单独覆盖。
#[derive(Debug, Clone)]
pub struct GridStyle {
    pub columns: Vec<GridTrack>,
    pub rows: Vec<GridTrack>,
    pub gap: f32,
    pub row_gap: Option<f32>,
    pub column_gap: Option<f32>,
    pub padding: Edges,
    /// 自动列：给最小列宽，按容器宽度算列数、每列等宽；这时 `columns` 必须为空。
    pub min_column_width: Option<f32>,
}

impl Default for GridStyle {
    fn default() -> Self {
        Self {
            columns: Vec::new(),
            rows: Vec::new(),
            gap: 0.0,
            row_gap: None,
            column_gap: None,
            padding: Edges::default(),
            min_column_width: None,
        }
    }
}

/// 表格样式（`View::table` 用）：列轨道、行距、整体 / 单元格内边距、表头底色与分隔线。
///
/// 列宽沿用 `GridTrack`；表格内部列间距固定 0，横向间隔由 `cell_padding` 提供，
/// 这样表头各格的底色能连成一整条。
///
/// 注意：表格单元格会撑满列宽，`Auto` 轨道会按整张表宽度计量；表格列请用
/// `Fixed` / `Percent` / `Fraction`。
#[derive(Debug, Clone)]
pub struct TableStyle {
    pub columns: Vec<GridTrack>,
    pub row_gap: f32,
    /// 表格外框内边距。
    pub padding: Edges,
    /// 每个单元格的内边距。
    pub cell_padding: Edges,
    /// 表头行的底色；`None` 不画表头底色。
    pub header_background: Option<Color>,
    /// 分隔线颜色。
    pub separator_color: Color,
    /// 分隔线粗细（点）；<= 0 时 `separator` 不占行。
    pub separator_thickness: f32,
    /// 单元格内容在行高里的纵向对齐：单元格撑满整行高度，标签与右侧开关 / 按钮因此能按行垂直居中。
    pub cell_justify: Justify,
}

impl TableStyle {
    /// 只给列轨道，其余用缺省。
    pub fn new(columns: Vec<GridTrack>) -> Self {
        Self {
            columns,
            ..Self::default()
        }
    }
}

impl Default for TableStyle {
    fn default() -> Self {
        Self {
            columns: vec![GridTrack::Fraction(1.0)],
            row_gap: 0.0,
            padding: Edges::default(),
            cell_padding: Edges {
                left: 8.0,
                right: 8.0,
                top: 4.0,
                bottom: 4.0,
            },
            header_background: None,
            separator_color: Color::rgb(58, 58, 70),
            separator_thickness: 1.0,
            cell_justify: Justify::Start,
        }
    }
}

/// `View::table` 的构建作用域。
pub struct Table<'a> {
    view: &'a mut View,
    grid: NodeId,
    previous: NodeId,
    columns: usize,
    row: usize,
    cell_padding: Edges,
    header_background: Option<Color>,
    separator_color: Color,
    separator_thickness: f32,
    /// 单元格内容纵向对齐。
    cell_justify: Justify,
}

impl Drop for Table<'_> {
    fn drop(&mut self) {
        self.view.current = self.previous;
    }
}

impl Table<'_> {
    /// 表头行：各格用 `header_background` 作底色。
    pub fn header(&mut self, add: impl FnOnce(&mut TableRow<'_>)) {
        self.row_inner(true, add);
    }

    /// 普通数据行。
    pub fn row(&mut self, add: impl FnOnce(&mut TableRow<'_>)) {
        self.row_inner(false, add);
    }

    /// 占满整行的内容（空状态、错误提示等）。
    pub fn spanning(&mut self, add: impl FnOnce(&mut View)) -> NodeId {
        self.view.current = self.grid;
        let id = self.view.panel(
            PanelStyle {
                background: Color::rgba(0, 0, 0, 0),
                radius: 0.0,
                padding: self.cell_padding,
                ..PanelStyle::default()
            },
            add,
        );
        self.view
            .set_grid_row(id, self.row)
            .set_grid_column(id, 0)
            .set_column_span(id, self.columns)
            .set_width_percent(id, 1.0);
        self.row += 1;
        id
    }

    /// 一行分隔线；占满整行，粗细由样式给。
    pub fn separator(&mut self) {
        if self.separator_thickness <= 0.0 {
            return;
        }
        self.view.current = self.grid;
        let id = self.view.panel(
            PanelStyle {
                background: self.separator_color,
                radius: 0.0,
                padding: Edges::default(),
                ..PanelStyle::default()
            },
            |_| {},
        );
        self.view
            .set_grid_row(id, self.row)
            .set_grid_column(id, 0)
            .set_column_span(id, self.columns)
            .set_height(id, self.separator_thickness)
            .set_width_percent(id, 1.0);
        self.row += 1;
    }

    fn row_inner(&mut self, header: bool, add: impl FnOnce(&mut TableRow<'_>)) {
        self.view.current = self.grid;
        {
            let mut row = TableRow {
                view: &mut *self.view,
                grid: self.grid,
                row: self.row,
                column: 0,
                columns: self.columns,
                cell_padding: self.cell_padding,
                header_background: self.header_background,
                header,
                justify: self.cell_justify,
            };
            add(&mut row);
        }
        self.row += 1;
    }
}

/// 表格里的一行；`cell` 自动按列往后排。
pub struct TableRow<'a> {
    view: &'a mut View,
    grid: NodeId,
    row: usize,
    column: usize,
    columns: usize,
    cell_padding: Edges,
    header_background: Option<Color>,
    header: bool,
    /// 单元格内容纵向对齐。
    justify: Justify,
}

impl TableRow<'_> {
    /// 放一个单元格，内容由 `add` 画到单元格里。
    pub fn cell(&mut self, add: impl FnOnce(&mut View)) -> NodeId {
        self.cell_span(1, add)
    }

    /// 放一个跨 `span` 列的单元格。
    pub fn cell_span(&mut self, span: usize, add: impl FnOnce(&mut View)) -> NodeId {
        let column = self.column.min(self.columns.saturating_sub(1));
        let span = span.max(1).min(self.columns.saturating_sub(column).max(1));
        let background = if self.header {
            self.header_background.unwrap_or(Color::rgba(0, 0, 0, 0))
        } else {
            Color::rgba(0, 0, 0, 0)
        };
        self.view.current = self.grid;
        let id = self.view.container(
            NodeKind::Container,
            LayoutSpec::Flex {
                direction: Axis::Column,
                wrap: false,
                justify: self.justify,
                align: Align::Start,
                gap: 8.0,
            },
            self.cell_padding,
            Widget::Panel {
                style: PanelStyle {
                    background,
                    radius: 0.0,
                    padding: self.cell_padding,
                    ..PanelStyle::default()
                },
            },
            add,
        );
        self.view
            .set_grid_row(id, self.row)
            .set_grid_column(id, column)
            .set_column_span(id, span)
            .set_width_percent(id, 1.0)
            // 撑满整行高度：行高由最高的那个单元格（开关 / 按钮）决定，标签才能按行垂直居中。
            .set_align_self(id, Align::Stretch);
        self.column += span;
        id
    }

    /// 单元格里放一行文字。
    pub fn label(&mut self, text: impl Into<String>, style: LabelStyle) -> NodeId {
        let text = text.into();
        self.cell(move |ui| {
            ui.label(text, style);
        })
    }

    /// 单元格里放一个文本块（自动换行 / 限制行数的说明文字）。
    pub fn text_block(&mut self, text: impl Into<String>, style: TextBlockStyle) -> NodeId {
        let text = text.into();
        self.cell(move |ui| {
            ui.text_block(text, style);
        })
    }

    /// 空单元格（保留内边距）。
    pub fn blank(&mut self) -> NodeId {
        self.cell(|_| {})
    }
}

#[derive(Debug, Clone)]
enum Widget {
    Label {
        text: String,
        style: LabelStyle,
    },
    TextBlock {
        text: String,
        style: TextBlockStyle,
    },
    /// 静态位图；尺寸由布局决定，缺省按像素自然尺寸（按 DPI 折算成点）。
    Image {
        image: Arc<Pixmap>,
    },
    Button {
        name: String,
        text: String,
        style: ButtonStyle,
    },
    RadioButton {
        name: String,
        style: RadioButtonStyle,
        progress: f32,
    },
    CheckBox {
        name: String,
        style: CheckBoxStyle,
        progress: f32,
    },
    Switch {
        name: String,
        style: SwitchStyle,
        progress: f32,
        position: f32,
    },
    NumericSlideRail {
        name: String,
        style: NumericSlideRailStyle,
    },
    /// 静态加载条：只有轨道与滑块两个胶囊，无命中区域。
    LoadingBar {
        style: LoadingBarStyle,
        value: u8,
    },
    ButtonSlideRail {
        name: String,
        style: ButtonSlideRailStyle,
        /// 动画中的滑块位置，单位是项目下标，可为小数。
        position: f32,
    },
    DropDownButton {
        name: String,
        style: DropDownButtonStyle,
        /// 可编辑模式下的自绘编辑器；`None` 时只画普通标签。
        editor: Option<Rc<RefCell<cloud_ui_text::Editor>>>,
        geometry: Option<Rc<text_edit::TextGeometry>>,
        focused: bool,
        caret_visible: bool,
    },
    Panel {
        style: PanelStyle,
    },
    SelfDrawingPanel {
        name: String,
        style: SelfDrawingPanelStyle,
        draw: self_drawing_panel::SelfDrawingPanelDraw,
    },
    /// 篮子：圆角矩形 + 边框 + 提示文字；`geometry` 记录这一帧的窗口矩形供拖放命中。
    Basket {
        style: BasketStyle,
        geometry: Rc<Cell<Rect>>,
    },
    ScrollablePage {
        name: String,
        style: ScrollablePageStyle,
        state: ScrollablePageState,
    },
    ListBox {
        name: String,
        items: Vec<ListItem>,
        style: ListBoxStyle,
        state: ListBoxState,
        /// `list_box.subpage` 行模板预排版结果；`None` = 普通文本行。
        prebuilt: Option<Vec<list_box::PrebuiltRow>>,
    },
    TileGrid {
        name: String,
        style: TileGridStyle,
        items: Vec<TileItem>,
        geometry: TileGridGeometry,
    },
    TextList {
        name: String,
        items: Vec<String>,
        query: String,
        sort: bool,
        style: cloud_ui_render::TextListStyle,
        state: TextListState,
    },
    /// 自绘文本输入：文字、选区和光标全部走文档元素。
    SelfDrawnTextEdit {
        name: String,
        editor: Rc<RefCell<cloud_ui_text::Editor>>,
        geometry: Rc<text_edit::TextGeometry>,
        style: TextEditStyle,
        multiline: bool,
        focused: bool,
        caret_visible: bool,
    },
    TitleBar {
        style: TitleBarStyle,
    },
    IconButton {
        name: String,
        svg: &'static str,
        glyph: Option<WindowGlyph>,
        style: IconButtonStyle,
    },
    Container,
    Spacer,
    /// 无滚动、无绘制的裁剪容器：只把子元素的可见区域 / 文本宿主 clip 收进来。
    Clip {
        /// 内容所属的 ActivePanel 序号；`None` 是普通裁剪容器。
        panel: Option<usize>,
        /// 合成整层内容时的不透明度；`255` = 完全不透明。
        opacity: u8,
    },
    /// 只登记一块命中区域、不绘制；用于挡住下层控件的面板表面。
    HitSurface {
        name: String,
        handlers: Vec<(String, String)>,
    },
}

/// 一棵可布局的控件树。
pub struct View {
    tree: PageTree,
    widgets: HashMap<NodeId, Widget>,
    current: NodeId,
    width: f32,
    height: f32,
    background: Option<(Color, f32)>,
    pointer: Option<(f32, f32)>,
    pages: HashMap<String, ScrollablePageMetrics>,
    /// 当前窗口的 DPI 缩放（96 = 1.0）；单选按钮的物理像素尺寸按它换算成点。
    scale: f32,

    /// 已登记的 ActivePanel 数量；作为面板层级序号。
    panel_count: usize,

    /// 当前正在构建的覆盖层坐标原点（绝对文档坐标）；根覆盖层为 (0, 0)。
    overlay_origin: (f32, f32),

    /// 本次构建里按 group 收集的单选按钮：`(index, value, node)`。
    radio_groups: HashMap<String, Vec<(u64, bool, NodeId)>>,

    /// 上一次 `build_with_shaper` 的布局结果；子页面 / 行模板按节点取尺寸用。
    last_layout: Option<LayoutResult>,
}

/// 一次 emit 的目标容器。
struct Target<'a> {
    elements: &'a mut Vec<Element>,

    /// 元素坐标要减掉的累计原点（把绝对布局坐标变成当前面板的局部坐标）。
    origin: (f32, f32),

    /// 当前坐标系的 (0, 0) 在文档里的实际位置；区域命中框用它换算成绝对坐标。
    drawn: (f32, f32),

    /// 当前可见区域（绝对坐标）；滚动容器里生成的区域按它裁剪。
    clip: Option<Rect>,

    /// 当前子树所在的面板序号；`None` 表示普通页面内容。
    panel: Option<usize>,

    /// 当前子树处于淡入层：文本宿主先不发射，等淡入结束再出现。
    suppress_text_hosts: bool,
}

impl View {
    /// 建一棵铺满 `width × height`（点）的根页面；布局方向缺省为纵向。
    pub fn new(width: f32, height: f32) -> Self {
        let mut root = Node::new(NodeKind::Page);
        root.layout = LayoutSpec::Flex {
            direction: Axis::Column,
            wrap: false,
            justify: Justify::Start,
            align: Align::Start,
            gap: 0.0,
        };
        root.width = SizeSpec::Fixed(width.max(1.0));
        root.height = SizeSpec::Fixed(height.max(1.0));
        let tree = PageTree::new(root);
        FILL_ANIMATING.with(|flag| flag.set(false));
        Self {
            tree,
            widgets: HashMap::new(),
            current: 0,
            width,
            height,
            background: None,
            pointer: None,
            pages: HashMap::new(),
            scale: system_scale(),
            panel_count: 0,
            overlay_origin: (0.0, 0.0),
            radio_groups: HashMap::new(),
            last_layout: None,
        }
    }

    /// 当前窗口内容区尺寸（点）。
    pub fn size(&self) -> (f32, f32) {
        (self.width, self.height)
    }

    /// 设置窗口 DPI（96 = 100%）。单选按钮的 `diameter` 按物理像素解释，
    /// 边框固定 1 物理像素、填充圆固定比边框小 6 物理像素；不设置时按系统 DPI。
    pub fn set_dpi(&mut self, dpi: u32) {
        self.scale = (dpi.max(48) as f32) / 96.0;
    }

    /// 当前 DPI 缩放（96 DPI = 1.0）；按物理像素定尺寸的控件用。
    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// 当前指针位置（点）；列表盒用它算行悬停。
    pub fn pointer(&mut self, x: f32, y: f32) {
        self.pointer = Some((x, y));
    }

    /// 整窗背景色（画在所有内容之前）。
    pub fn background(&mut self, color: Color) {
        self.background = Some((color, 0.0));
    }

    /// 整窗圆角背景；无边框窗口用它做可见的圆角面板。
    pub fn background_rounded(&mut self, color: Color, radius: f32) {
        self.background = Some((color, radius.max(0.0)));
    }

    /// 纵向排列；子项宽度按各自尺寸测量，不自动拉伸到父宽。
    pub fn column(&mut self, style: StackStyle, add: impl FnOnce(&mut Self)) -> NodeId {
        self.flex(
            Axis::Column,
            false,
            Justify::Start,
            Align::Start,
            style,
            add,
        )
    }

    /// 横向排列。
    ///
    /// 单行 flex：**不换行、不压缩子项、也不裁剪**。子项按固有宽度排，总宽超过父容器时会画到容器外；
    /// 内容可能超宽时请拆成多行，或把长文本放进 `TextBlock` / 可滚动页面。
    pub fn row(&mut self, style: StackStyle, add: impl FnOnce(&mut Self)) -> NodeId {
        self.flex(Axis::Row, false, Justify::Start, Align::Center, style, add)
    }

    /// 通用 flex 容器：方向、换行、主轴 / 交叉轴对齐都可指定。
    ///
    /// `row` / `column` 是它的固定参数快捷方式；响应式布局用 `wrap = true`
    /// 让子项按自身宽度自动换行。
    pub fn flex(
        &mut self,
        direction: Axis,
        wrap: bool,
        justify: Justify,
        align: Align,
        style: StackStyle,
        add: impl FnOnce(&mut Self),
    ) -> NodeId {
        self.container(
            NodeKind::Stem,
            LayoutSpec::Flex {
                direction,
                wrap,
                justify,
                align,
                gap: style.gap,
            },
            style.padding,
            Widget::Container,
            add,
        )
    }

    /// 根级覆盖层：挂在 `View` 根页面（不是当前容器）下，铺满整个窗口，最后绘制。
    ///
    /// 覆盖层自身透明、不产生命中区域；子节点可用 [`View::set_position_absolute`]
    /// 放到窗口内容坐标里的任意位置。用于 ActivePanel 这类必须盖住页面内容的浮层。
    pub fn overlay_layer(&mut self, add: impl FnOnce(&mut Self)) -> NodeId {
        self.overlay_layer_at(0, add)
    }

    /// 在当前容器内建一层绝对定位、铺满父级的透明覆盖层；用于子页面里的嵌套面板。
    pub(crate) fn local_overlay_layer(&mut self, add: impl FnOnce(&mut Self)) -> NodeId {
        let parent = self.current;
        self.overlay_layer_at(parent, add)
    }

    fn overlay_layer_at(&mut self, parent: NodeId, add: impl FnOnce(&mut Self)) -> NodeId {
        let mut node = Node::new(NodeKind::Container);
        node.position = Position::Absolute;
        node.insets.left = Some(0.0);
        node.insets.top = Some(0.0);
        node.width = SizeSpec::Percent(1.0);
        node.height = SizeSpec::Percent(1.0);
        let previous = self.current;
        self.current = parent;
        let id = self.push(node, Widget::Container);
        self.current = id;
        add(self);
        self.current = previous;
        id
    }

    /// 设置当前覆盖层的绝对坐标原点，返回上一份。
    pub(crate) fn set_overlay_origin(&mut self, origin: (f32, f32)) -> (f32, f32) {
        std::mem::replace(&mut self.overlay_origin, origin)
    }

    /// 无滚动的裁剪容器：子内容超出自身矩形时裁掉，不画滚动条、不响应滚轮。
    pub fn clipped_container(&mut self, add: impl FnOnce(&mut Self)) -> NodeId {
        self.clip_container(None, 255, add)
    }

    /// 裁剪容器；`panel` 标出内容属于第几个浮层，`opacity` 控制整层内容的淡入。
    pub(crate) fn clip_container(
        &mut self,
        panel: Option<usize>,
        opacity: u8,
        add: impl FnOnce(&mut Self),
    ) -> NodeId {
        self.container(
            NodeKind::Container,
            LayoutSpec::Flex {
                direction: Axis::Column,
                wrap: false,
                justify: Justify::Start,
                align: Align::Start,
                gap: 0.0,
            },
            Edges::default(),
            Widget::Clip { panel, opacity },
            add,
        )
    }

    /// 只登记一块矩形命中区域，不绘制；用来挡住下层控件。
    pub fn hit_surface(&mut self, name: impl Into<String>) -> NodeId {
        self.hit_surface_with_handlers(name, Vec::new())
    }

    /// 同 [`View::hit_surface`]，但命中后带上事件处理器（给复合控件用）。
    pub fn hit_surface_with_handlers(
        &mut self,
        name: impl Into<String>,
        handlers: Vec<(String, String)>,
    ) -> NodeId {
        let mut node = Node::new(NodeKind::Control);
        node.width = SizeSpec::Percent(1.0);
        node.height = SizeSpec::Percent(1.0);
        self.push(
            node,
            Widget::HitSurface {
                name: name.into(),
                handlers,
            },
        )
    }

    /// 网格容器：子项按列 / 行轨道摆放，未指定位置时行优先自动流。
    ///
    /// 轨道尺寸用点（`Fixed` / `Percent` / `Auto` / `Fraction`）；`Fraction` 需要容器宽度确定，
    /// 通常配 `set_width_percent(1.0)`。`min_column_width` 给了就按容器宽度自动算等宽列数，
    /// 这时 `columns` 留空。
    pub fn grid(&mut self, style: GridStyle, add: impl FnOnce(&mut Self)) -> NodeId {
        let GridStyle {
            columns,
            rows,
            gap,
            row_gap,
            column_gap,
            padding,
            min_column_width,
        } = style;
        self.container(
            NodeKind::Stem,
            LayoutSpec::Grid {
                columns,
                rows,
                gap,
                row_gap,
                column_gap,
                min_column_width,
            },
            padding,
            Widget::Container,
            add,
        )
    }

    /// 表格：列轨道 + 表头 / 数据行 / 分隔线 / 整行内容。
    ///
    /// 用法：
    ///
    /// ```ignore
    /// let table = view.table(TableStyle::new(vec![
    ///     GridTrack::Fraction(1.0),
    ///     GridTrack::Fixed(120.0),
    /// ]), |table| {
    ///     table.header(|row| {
    ///         row.label("名称", LabelStyle::default());
    ///         row.label("操作", LabelStyle::default());
    ///     });
    ///     table.separator();
    ///     table.row(|row| {
    ///         row.label("示例", LabelStyle::default());
    ///         row.cell(|ui| {
    ///             ui.button("remove", "删除", ButtonStyle::default());
    ///         });
    ///     });
    /// });
    /// ```
    pub fn table(&mut self, style: TableStyle, add: impl FnOnce(&mut Table<'_>)) -> NodeId {
        let TableStyle {
            columns,
            row_gap,
            padding,
            cell_padding,
            header_background,
            separator_color,
            separator_thickness,
            cell_justify,
        } = style;
        let column_count = columns.len().max(1);
        let grid = self.grid(
            GridStyle {
                columns,
                rows: Vec::new(),
                gap: 0.0,
                row_gap: Some(row_gap),
                column_gap: Some(0.0),
                padding,
                min_column_width: None,
            },
            |_| {},
        );
        let previous = self.current;
        self.current = grid;
        let mut table = Table {
            view: self,
            grid,
            previous,
            columns: column_count,
            row: 0,
            cell_padding,
            header_background,
            separator_color,
            separator_thickness,
            cell_justify,
        };
        add(&mut table);
        grid
    }

    /// 有背景的容器。
    pub fn panel(&mut self, style: PanelStyle, add: impl FnOnce(&mut Self)) -> NodeId {
        self.container(
            NodeKind::Container,
            LayoutSpec::Flex {
                direction: Axis::Column,
                wrap: false,
                justify: Justify::Start,
                align: Align::Start,
                gap: 8.0,
            },
            style.padding,
            Widget::Panel { style },
            add,
        )
    }

    /// 自绘面板：绘制闭包按面板的**实际尺寸**生成元素与命中区域（局部坐标）。
    ///
    /// 缺省填满父容器；需要固定尺寸时用 [`View::set_width`] / [`View::set_height`]。
    /// 面板内部裁剪在自身矩形内，适合日历、预览图这类自由绘制但布局简单的控件。
    pub fn self_drawing_panel(
        &mut self,
        name: impl Into<String>,
        style: SelfDrawingPanelStyle,
        draw: impl Fn(&mut SelfDrawingPanelContext<'_>) + 'static,
    ) -> NodeId {
        let mut node = Node::new(NodeKind::Control);
        node.width = SizeSpec::Percent(1.0);
        node.height = SizeSpec::Percent(1.0);
        self.push(
            node,
            Widget::SelfDrawingPanel {
                name: name.into(),
                style,
                draw: self_drawing_panel::SelfDrawingPanelDraw::new(draw),
            },
        )
    }

    /// 篮子控件的视觉部分：圆角矩形区域、圆角矩形边框（实线 / 虚线）与居中提示文字。
    ///
    /// `geometry` 会在每帧构建时写入控件的窗口矩形，供 `AppLayout` 做文件拖放命中；
    /// 文件占用、读写与事件由 `AppLayout` 的 `basket` 节点负责。
    pub fn basket(&mut self, style: BasketStyle, geometry: Rc<Cell<Rect>>) -> NodeId {
        let mut node = Node::new(NodeKind::Control);
        node.width = SizeSpec::Percent(1.0);
        node.height = SizeSpec::Percent(1.0);
        self.push(node, Widget::Basket { style, geometry })
    }

    /// 固定高度、可垂直滚动的控件容器（可滚动页面）；内容超出视口时裁剪并画滚动条。
    ///
    /// 控件容器与子页面容器并列；这里只放普通控件。滚动偏移是共享句柄，
    /// 拖动滚动条 / 滚轮由窗口壳直接写；布局后可以读
    /// [`View::scrollable_page_metrics`] 拿到可滚范围。
    pub fn scrollable_page(
        &mut self,
        name: impl Into<String>,
        style: ScrollablePageStyle,
        state: ScrollablePageState,
        add: impl FnOnce(&mut Self),
    ) -> NodeId {
        let mut node = Node::new(NodeKind::Container);
        node.layout = LayoutSpec::Flex {
            direction: Axis::Column,
            wrap: false,
            justify: Justify::Start,
            align: Align::Start,
            gap: style.gap,
        };
        node.padding = scrollable_page::content_padding(&style);
        node.width = SizeSpec::Percent(1.0);
        node.height = SizeSpec::Fixed(style.height);
        node.scroll_vertical = true;
        let id = self.push(
            node,
            Widget::ScrollablePage {
                name: name.into(),
                style,
                state,
            },
        );
        let previous = self.current;
        self.current = id;
        add(self);
        self.current = previous;
        id
    }

    /// 一行文字。
    pub fn label(&mut self, text: impl Into<String>, style: LabelStyle) -> NodeId {
        let mut node = Node::new(NodeKind::Control);
        node.width = SizeSpec::Auto;
        node.height = SizeSpec::Auto;
        self.push(
            node,
            Widget::Label {
                text: text.into(),
                style,
            },
        )
    }

    /// 一行文字；宽度不够时截断成「…」，在横向 flex 行里会先按剩余宽度收缩。
    pub fn ellipsis_label(&mut self, text: impl Into<String>, style: LabelStyle) -> NodeId {
        let id = self.label(text, style);
        self.node_mut(id).truncate = true;
        id
    }

    /// 多行文本块；`style.auto_text_wrapping` 为真时按控件宽度自动折行。
    ///
    /// 自动换行需要确定的宽度：先在 `View` 里调 `set_width` / `set_width_percent` /
    /// `set_align_self(Align::Stretch)`，否则按父容器可用宽度折行。
    pub fn text_block(&mut self, text: impl Into<String>, style: TextBlockStyle) -> NodeId {
        let mut node = Node::new(NodeKind::Control);
        node.width = SizeSpec::Auto;
        node.height = SizeSpec::Auto;
        self.push(
            node,
            Widget::TextBlock {
                text: text.into(),
                style,
            },
        )
    }

    /// 一张静态位图；缺省按位图像素尺寸（按 DPI 折算成点）占位，可用
    /// `set_width` / `set_height` / `set_width_percent` 等覆盖。位图会被拉伸到节点矩形。
    pub fn image(&mut self, image: Arc<Pixmap>) -> NodeId {
        let mut node = Node::new(NodeKind::Control);
        node.width = SizeSpec::Auto;
        node.height = SizeSpec::Auto;
        self.push(node, Widget::Image { image })
    }

    /// 一个可点击按钮；`name` 会出现在 `AppEvent::RegionClicked` 里。
    pub fn button(
        &mut self,
        name: impl Into<String>,
        text: impl Into<String>,
        style: ButtonStyle,
    ) -> NodeId {
        let mut node = Node::new(NodeKind::Control);
        node.width = SizeSpec::Auto;
        node.height = SizeSpec::Fixed(style.height);
        self.push(
            node,
            Widget::Button {
                name: name.into(),
                text: text.into(),
                style,
            },
        )
    }

    /// 一个单选按钮；`name` 会出现在 `AppEvent::RegionClicked` /
    /// [`AppEvent::RadioButtonChanged`](crate::AppEvent::RadioButtonChanged) 里。
    pub fn radio_button(&mut self, name: impl Into<String>, style: RadioButtonStyle) -> NodeId {
        let name = name.into();
        let group = style.group.clone();
        if let Some(entries) = self.radio_groups.get(&group) {
            assert!(
                !entries.iter().any(|(index, _, _)| *index == style.index),
                "单选按钮 group `{group}` 里 index `{}` 重复",
                style.index
            );
        }
        let index = style.index;
        let value = style.value;
        let progress = radio_progress(&name, value);
        let mut node = Node::new(NodeKind::Control);
        let size = style.diameter / self.scale;
        node.width = SizeSpec::Fixed(size);
        node.height = SizeSpec::Fixed(size);
        let id = self.push(
            node,
            Widget::RadioButton {
                name,
                style,
                progress,
            },
        );
        self.radio_groups
            .entry(group)
            .or_default()
            .push((index, value, id));
        id
    }

    /// 把这个 group 里 `index` 的按钮设为 `true`，同组其他按钮设为 `false`。
    ///
    /// 状态有变化时更新填充圆动画（80ms）；找不到 group / index 返回 `false`。
    pub fn radio_group_set_value(&mut self, group: &str, index: u64) -> bool {
        let Some(entries) = self.radio_groups.get(group).cloned() else {
            return false;
        };
        if !entries.iter().any(|(existing, _, _)| *existing == index) {
            return false;
        }
        for (existing, _, _) in entries {
            self.set_radio_value(group, existing, existing == index);
        }
        true
    }

    fn set_radio_value(&mut self, group: &str, index: u64, value: bool) {
        let Some(entries) = self.radio_groups.get_mut(group) else {
            return;
        };
        let Some((_, current, node)) = entries
            .iter_mut()
            .find(|(existing, _, _)| *existing == index)
        else {
            return;
        };
        if *current == value {
            return;
        }
        *current = value;
        let node = *node;
        let Some(Widget::RadioButton {
            name,
            style,
            progress,
        }) = self.widgets.get_mut(&node)
        else {
            return;
        };
        style.value = value;
        *progress = radio_progress(name, value);
    }

    /// 这个 group 里 `value == true` 的单选按钮序号；全为 false 返回 -1。
    ///
    /// 要在这一组的按钮都加进 `View` 之后调用（构建顺序靠前的按钮看不到后面还没加的）。
    pub fn radio_group_get_value(&self, group: &str) -> i64 {
        self.radio_groups
            .get(group)
            .and_then(|entries| {
                entries
                    .iter()
                    .find(|(_, value, _)| *value)
                    .map(|(index, _, _)| *index as i64)
            })
            .unwrap_or(-1)
    }

    /// 一个复选框；`name` 会出现在 `AppEvent::RegionClicked` /
    /// [`AppEvent::CheckBoxChanged`](crate::AppEvent::CheckBoxChanged) 里。
    pub fn check_box(&mut self, name: impl Into<String>, style: CheckBoxStyle) -> NodeId {
        let name = name.into();
        let progress = check_progress(&name, style.value);
        let mut node = Node::new(NodeKind::Control);
        let size = style.size / self.scale;
        node.width = SizeSpec::Fixed(size);
        node.height = SizeSpec::Fixed(size);
        self.push(
            node,
            Widget::CheckBox {
                name,
                style,
                progress,
            },
        )
    }

    /// 一个开关；`name` 会出现在 `AppEvent::RegionClicked` /
    /// [`AppEvent::SwitchChanged`](crate::AppEvent::SwitchChanged) 里。
    pub fn switch(&mut self, name: impl Into<String>, style: SwitchStyle) -> NodeId {
        let name = name.into();
        let (progress, position) = switch_progress(&name, style.value);
        let mut node = Node::new(NodeKind::Control);
        node.width = SizeSpec::Fixed(style.width() / self.scale);
        node.height = SizeSpec::Fixed(style.height / self.scale);
        self.push(
            node,
            Widget::Switch {
                name,
                style,
                progress,
                position,
            },
        )
    }

    /// 复选框 + 静态文字标签；整行可点击切换，标签本身不产生事件。
    pub fn check_box_with_label(
        &mut self,
        name: impl Into<String>,
        style: CheckBoxStyle,
        label: impl Into<String>,
        label_style: LabelStyle,
        gap: f32,
    ) -> NodeId {
        let name = name.into();
        let label = label.into();
        let handlers = if style.enabled {
            vec![("check_box_value".to_owned(), style.value.to_string())]
        } else {
            vec![("disabled".to_owned(), String::new())]
        };
        let label_style = disabled_label_style(style.enabled, label_style);
        let label_name = name.clone();
        self.control_with_label(
            gap,
            move |ui| {
                ui.check_box(name.clone(), style);
            },
            &label_name,
            label,
            label_style,
            handlers,
        )
    }

    /// 单选按钮 + 静态文字标签；整行可点击选中，标签本身不产生事件。
    pub fn radio_button_with_label(
        &mut self,
        name: impl Into<String>,
        style: RadioButtonStyle,
        label: impl Into<String>,
        label_style: LabelStyle,
        gap: f32,
    ) -> NodeId {
        let name = name.into();
        let label = label.into();
        let handlers = if style.enabled {
            vec![
                ("radio_changed".to_owned(), style.group.clone()),
                ("radio_value".to_owned(), style.value.to_string()),
            ]
        } else {
            vec![("disabled".to_owned(), String::new())]
        };
        let label_style = disabled_label_style(style.enabled, label_style);
        let label_name = name.clone();
        self.control_with_label(
            gap,
            move |ui| {
                ui.radio_button(name.clone(), style);
            },
            &label_name,
            label,
            label_style,
            handlers,
        )
    }

    /// 开关 + 静态文字标签；整行可点击切换，标签本身不产生事件。
    pub fn switch_with_label(
        &mut self,
        name: impl Into<String>,
        style: SwitchStyle,
        label: impl Into<String>,
        label_style: LabelStyle,
        gap: f32,
    ) -> NodeId {
        let name = name.into();
        let label = label.into();
        let handlers = if style.enabled {
            vec![("switch_value".to_owned(), style.value.to_string())]
        } else {
            vec![("disabled".to_owned(), String::new())]
        };
        let label_style = disabled_label_style(style.enabled, label_style);
        let label_name = name.clone();
        self.control_with_label(
            gap,
            move |ui| {
                ui.switch(name.clone(), style);
            },
            &label_name,
            label,
            label_style,
            handlers,
        )
    }

    /// 复合控件公共部分：横向一行「控件 + 静态文字」，再盖一层整行命中区域。
    ///
    /// 标签用省略号截断版本：放进窄列（比如自动列网格的单元格）时长文字缩成「…」，
    /// 不会顶出格子盖到旁边的控件。
    fn control_with_label(
        &mut self,
        gap: f32,
        add_control: impl FnOnce(&mut Self),
        name: &str,
        label: String,
        label_style: LabelStyle,
        handlers: Vec<(String, String)>,
    ) -> NodeId {
        let row = self.row(StackStyle::gap(gap), |ui| {
            add_control(ui);
            ui.ellipsis_label(label, label_style);
        });
        let previous = self.current;
        self.current = row;
        self.local_overlay_layer(|ui| {
            ui.hit_surface_with_handlers(name, handlers);
        });
        self.current = previous;
        row
    }

    /// 一个数值滑轨；只有圆形滑块写命中区域，拖动时派
    /// [`AppEvent::SlideRailChanged`](crate::AppEvent::SlideRailChanged)。
    pub fn numeric_slide_rail(
        &mut self,
        name: impl Into<String>,
        style: NumericSlideRailStyle,
    ) -> NodeId {
        let mut node = Node::new(NodeKind::Control);
        node.width = SizeSpec::Fixed(style.width / self.scale);
        node.height = SizeSpec::Fixed(SLIDE_RAIL_THUMB_SIZE / self.scale);
        self.push(
            node,
            Widget::NumericSlideRail {
                name: name.into(),
                style,
            },
        )
    }

    /// 一个下拉式按钮；点击 windowless edit 之外的区域切换展开状态。
    pub fn drop_down_button(
        &mut self,
        name: impl Into<String>,
        style: DropDownButtonStyle,
    ) -> NodeId {
        self.drop_down_button_edit(name, style, None, None, false, false)
    }

    /// 可编辑下拉按钮：文字区由自绘编辑器提供，背景和箭头仍画成按钮。
    pub(crate) fn drop_down_button_edit(
        &mut self,
        name: impl Into<String>,
        style: DropDownButtonStyle,
        editor: Option<Rc<RefCell<cloud_ui_text::Editor>>>,
        geometry: Option<Rc<text_edit::TextGeometry>>,
        focused: bool,
        caret_visible: bool,
    ) -> NodeId {
        let mut node = Node::new(NodeKind::Control);
        node.width = SizeSpec::Fixed(style.width.max(0.0));
        node.height = SizeSpec::Fixed(style.height.max(0.0));
        self.push(
            node,
            Widget::DropDownButton {
                name: name.into(),
                style,
                editor,
                geometry,
                focused,
                caret_visible,
            },
        )
    }

    /// 固定尺寸的空位。
    pub fn spacer(&mut self, width: f32, height: f32) -> NodeId {
        let mut node = Node::new(NodeKind::Control);
        node.width = SizeSpec::Fixed(width);
        node.height = SizeSpec::Fixed(height);
        self.push(node, Widget::Spacer)
    }

    /// 给节点设固定宽度（点）；负数按 0 处理。
    ///
    /// 尺寸是**布局点**（96 DPI 下 1 点 = 1 像素），不是控件样式里那种物理像素；
    /// 只改变布局盒，控件自己的绘制尺寸（如单选圆的直径）仍由样式决定。
    pub fn set_width(&mut self, id: NodeId, width: f32) -> &mut Self {
        self.node_mut(id).width = SizeSpec::Fixed(width.max(0.0));
        self
    }

    /// 宽度占父容器内容宽度的比例（0–1），超出范围夹到 0 / 1。
    pub fn set_width_percent(&mut self, id: NodeId, ratio: f32) -> &mut Self {
        self.node_mut(id).width = SizeSpec::Percent(ratio.clamp(0.0, 1.0));
        self
    }

    /// 宽度恢复为由内容 / 父布局决定。
    pub fn set_width_auto(&mut self, id: NodeId) -> &mut Self {
        self.node_mut(id).width = SizeSpec::Auto;
        self
    }

    /// 固定高度（点）；负数按 0 处理。
    pub fn set_height(&mut self, id: NodeId, height: f32) -> &mut Self {
        self.node_mut(id).height = SizeSpec::Fixed(height.max(0.0));
        self
    }

    /// 高度占父容器内容高度的比例（0–1），超出范围夹到 0 / 1。
    pub fn set_height_percent(&mut self, id: NodeId, ratio: f32) -> &mut Self {
        self.node_mut(id).height = SizeSpec::Percent(ratio.clamp(0.0, 1.0));
        self
    }

    /// 高度恢复为由内容 / 父布局决定。
    pub fn set_height_auto(&mut self, id: NodeId) -> &mut Self {
        self.node_mut(id).height = SizeSpec::Auto;
        self
    }

    /// 最小宽度（点）。
    pub fn set_min_width(&mut self, id: NodeId, width: f32) -> &mut Self {
        self.node_mut(id).min_width = width.max(0.0);
        self
    }

    /// 最大宽度（点）；缺省不限制。
    pub fn set_max_width(&mut self, id: NodeId, width: f32) -> &mut Self {
        self.node_mut(id).max_width = width.max(0.0);
        self
    }

    /// 最小高度（点）。
    pub fn set_min_height(&mut self, id: NodeId, height: f32) -> &mut Self {
        self.node_mut(id).min_height = height.max(0.0);
        self
    }

    /// 最大高度（点）；缺省不限制。
    pub fn set_max_height(&mut self, id: NodeId, height: f32) -> &mut Self {
        self.node_mut(id).max_height = height.max(0.0);
        self
    }

    /// 父容器有剩余空间时，按 `grow` 的比例分给这个节点；0 表示不参与分配。
    pub fn set_grow(&mut self, id: NodeId, grow: f32) -> &mut Self {
        self.node_mut(id).grow = grow.max(0.0);
        self
    }

    /// 空间不足时按 `shrink` 的比例压缩这个节点；缺省 1。
    pub fn set_shrink(&mut self, id: NodeId, shrink: f32) -> &mut Self {
        self.node_mut(id).shrink = shrink.max(0.0);
        self
    }

    /// 覆盖父容器的交叉轴对齐方式（`Align::Start` / `Center` / `End` / `Stretch`）。
    pub fn set_align_self(&mut self, id: NodeId, align: Align) -> &mut Self {
        self.node_mut(id).align_self = Some(align);
        self
    }

    /// 把节点改成绝对定位；`x` / `y` 相对父节点 padding box。
    pub fn set_position_absolute(&mut self, id: NodeId, x: f32, y: f32) -> &mut Self {
        let node = self.node_mut(id);
        node.position = Position::Absolute;
        node.insets.left = Some(x);
        node.insets.top = Some(y);
        self
    }

    /// 放在网格的第几列（0 起）；不设置时按自动流。
    pub fn set_grid_column(&mut self, id: NodeId, column: usize) -> &mut Self {
        self.node_mut(id).grid_column = Some(column);
        self
    }

    /// 放在网格的第几行（0 起）；不设置时按自动流。
    pub fn set_grid_row(&mut self, id: NodeId, row: usize) -> &mut Self {
        self.node_mut(id).grid_row = Some(row);
        self
    }

    /// 横向跨几列；至少 1。
    pub fn set_column_span(&mut self, id: NodeId, span: usize) -> &mut Self {
        self.node_mut(id).column_span = span.max(1);
        self
    }

    /// 纵向跨几行；至少 1。
    pub fn set_row_span(&mut self, id: NodeId, span: usize) -> &mut Self {
        self.node_mut(id).row_span = span.max(1);
        self
    }

    /// 按 id 取节点；`NodeId` 只能来自同一个 `View`，越界按调用错误 panic。
    fn node_mut(&mut self, id: NodeId) -> &mut Node {
        &mut self.tree.nodes[id]
    }

    /// 上一次 `build` 时某个可滚动页面容器的可滚范围。
    pub fn scrollable_page_metrics(&self, name: &str) -> Option<ScrollablePageMetrics> {
        self.pages.get(name).copied()
    }

    /// 量文字并生成 Document。`measure` 一般传 `Painter::measure_text` 的闭包。
    pub fn build<F>(&mut self, measure: F) -> Document
    where
        F: FnMut(&str, FontSlot, f32) -> (f32, f32),
    {
        self.build_with_shaper(MeasureShaper::new(measure))
    }

    /// 用带整形能力的 shaper 生成 Document；需要连字 / 字形簇时走这里。
    /// 上一次 `build` 后某个节点的布局矩形（点）。
    pub fn node_rect(&self, id: NodeId) -> Option<Rect> {
        self.last_layout.as_ref()?.rect(id)
    }

    pub fn build_with_shaper<S: TextShaper>(&mut self, mut shaper: S) -> Document {
        self.pages.clear();
        let constraints = Constraints {
            min_width: 0.0,
            max_width: self.width,
            min_height: 0.0,
            max_height: self.height,
        };
        let result = {
            let mut adapter = MeasureAdapter {
                widgets: &self.widgets,
                tree: &self.tree,
                shaper: &mut shaper,
                scale: self.scale,
            };
            layout(&self.tree, constraints, &mut adapter)
        };
        self.last_layout = Some(result.clone());

        let mut document = Document::empty(self.width, self.height);
        if let Some((color, radius)) = self.background {
            document.elements.push(Element::Rect {
                x: 0.0,
                y: 0.0,
                width: self.width,
                height: self.height,
                radius,
                color,
            });
        }
        let mut pages = HashMap::new();
        {
            let mut target = Target {
                elements: &mut document.elements,
                origin: (0.0, 0.0),
                drawn: (0.0, 0.0),
                clip: None,
                panel: None,
                suppress_text_hosts: false,
            };
            self.emit(
                0,
                &result,
                &mut target,
                &mut document.regions,
                &mut document.scroll_targets,
                &mut shaper,
                &mut pages,
            );
        }
        self.pages = pages;
        document.animating = FILL_ANIMATING.with(Cell::get);
        document
    }

    fn container(
        &mut self,
        kind: NodeKind,
        layout_spec: LayoutSpec,
        padding: Edges,
        widget: Widget,
        add: impl FnOnce(&mut Self),
    ) -> NodeId {
        let mut node = Node::new(kind);
        node.layout = layout_spec;
        node.padding = padding;
        let id = self.push(node, widget);
        let previous = self.current;
        self.current = id;
        add(self);
        self.current = previous;
        id
    }

    fn push(&mut self, node: Node, widget: Widget) -> NodeId {
        let parent = self.current;
        let id = self.tree.push(node);
        self.tree.nodes[parent].children.push(id);
        self.widgets.insert(id, widget);
        id
    }

    /// 递归生成元素；可滚动页面会另起一层坐标并把子元素塞进裁剪面板。
    #[allow(clippy::too_many_arguments)]
    fn emit(
        &self,
        id: NodeId,
        result: &LayoutResult,
        target: &mut Target<'_>,
        regions: &mut Vec<Region>,
        scroll_targets: &mut Vec<ScrollTarget>,
        shaper: &mut dyn TextShaper,
        pages: &mut HashMap<String, ScrollablePageMetrics>,
    ) {
        let Some(rect) = result.rect(id) else {
            return;
        };
        let local = Rect::new(
            rect.x - target.origin.0,
            rect.y - target.origin.1,
            rect.width,
            rect.height,
        );
        let drawn = target.drawn;
        let clip = target.clip;

        match self.widgets.get(&id) {
            Some(Widget::ScrollablePage { name, style, state }) => {
                let client = scrollable_page::client_rect(style, rect.width, rect.height);
                let content_top = rect.y + client.y + style.padding.top;
                let mut content_bottom = content_top;
                for child in &self.tree.nodes[id].children {
                    content_bottom = content_bottom.max(self.subtree_bottom(*child, result));
                }
                let viewport = client.height;
                let content_height =
                    (content_bottom - content_top + style.padding.bottom).max(viewport);
                let metrics = ScrollablePageMetrics {
                    rect: Rect::new(
                        drawn.0 + local.x + client.x,
                        drawn.1 + local.y + client.y,
                        client.width,
                        client.height,
                    ),
                    content_height,
                    viewport_height: viewport,
                };
                let offset = metrics.clamp(state.offset.get());
                state.offset.set(offset);
                let mut panel = scrollable_page::panel(style, local);
                let client_clip = Rect::new(
                    rect.x + client.x,
                    rect.y + client.y,
                    client.width,
                    client.height,
                );
                let client_clip = intersect_rect(clip, client_clip);
                // 外层页面的滚动目标先登记：子控件（text_box / 列表）后登记，
                // 指针在子控件上时滚轮 / 滑块优先给子控件。
                if metrics.max_scroll() > 0.5 {
                    let origin = (drawn.0 + local.x, drawn.1 + local.y);
                    let rects = scrollable_page::scrollbar_rects(
                        style,
                        local.width,
                        local.height,
                        metrics,
                        offset,
                    );
                    let (track, thumb) = rects
                        .map_or(((0.0, 0.0, 0.0, 0.0), (0.0, 0.0, 0.0, 0.0)), |rects| {
                            (rects.track, rects.thumb)
                        });
                    scroll_targets.push(ScrollTarget {
                        name: name.clone(),
                        axis: ScrollAxis::Vertical,
                        area: origin_add(origin, (0.0, 0.0, local.width, local.height)),
                        track: origin_add(origin, track),
                        thumb: origin_add(origin, thumb),
                        max: metrics.max_scroll(),
                        step: (metrics.max_scroll() * scrollable_page::WHEEL_STEP_RATIO).max(1.0),
                        smooth: true,
                        handle: state.offset.clone(),
                    });
                }
                let mut client_panel = scrollable_page::client_panel(client);
                {
                    let mut child_target = Target {
                        elements: &mut client_panel.children,
                        origin: (rect.x + client.x, rect.y + client.y + offset),
                        drawn: (drawn.0 + local.x + client.x, drawn.1 + local.y + client.y),
                        clip: client_clip,
                        panel: target.panel,
                        suppress_text_hosts: target.suppress_text_hosts,
                    };
                    for child in &self.tree.nodes[id].children {
                        self.emit(
                            *child,
                            result,
                            &mut child_target,
                            regions,
                            scroll_targets,
                            shaper,
                            pages,
                        );
                    }
                }
                panel.children.push(Element::SelfDrawingPanel(client_panel));
                scrollable_page::push_scrollbar(&mut panel, style, metrics, offset);
                target.elements.push(Element::SelfDrawingPanel(panel));
                pages.insert(name.clone(), metrics);
                return;
            }
            Some(Widget::Panel { style }) => add_panel(target.elements, local, style, self.scale),
            Some(Widget::SelfDrawingPanel { name, style, draw }) => add_self_drawing_panel(
                target.elements,
                regions,
                local,
                drawn,
                clip,
                name,
                style,
                draw,
                self.pointer,
                self.scale,
                &mut |text, slot, size| shaper.measure(text, slot, size, None, true),
            ),
            Some(Widget::Basket { style, geometry }) => basket::add_basket(
                target.elements,
                local,
                drawn,
                style,
                geometry,
                self.scale,
                shaper,
            ),
            Some(Widget::Label { text, style }) => {
                // 只有真的放不下才走省略号路径：布局给出的宽度和这里量的是同一套字形，
                // 刚好相等时按普通文字画，避免在「勉强放下」的边界上多出一个「…」。
                let truncated = self.tree.nodes[id].truncate && {
                    let (natural, _) =
                        shaper.measure(text, style.slot, style.size, style.family.as_deref(), true);
                    natural > local.width + 0.01
                };
                if truncated {
                    add_ellipsis_label(target.elements, local, text, style);
                } else {
                    add_label(target.elements, local, text, style);
                }
            }
            Some(Widget::TextBlock { text, style }) => {
                add_text_block(target.elements, local, text, style)
            }
            Some(Widget::Image { image }) => {
                target.elements.push(Element::StaticImage(StaticImage {
                    x: local.x,
                    y: local.y,
                    width: local.width,
                    height: local.height,
                    image: Arc::clone(image),
                }));
            }
            Some(Widget::Button { name, text, style }) => {
                let hovered = self.pointer.is_some_and(|(x, y)| {
                    let left = drawn.0 + local.x;
                    let top = drawn.1 + local.y;
                    x >= left
                        && x < left + local.width
                        && y >= top
                        && y < top + local.height
                        && clip.is_none_or(|clip| {
                            x >= clip.x
                                && x < clip.x + clip.width
                                && y >= clip.y
                                && y < clip.y + clip.height
                        })
                });
                add_button(
                    target.elements,
                    regions,
                    local,
                    self.scale,
                    drawn,
                    clip,
                    hovered,
                    name,
                    text,
                    style,
                    &mut |text, slot, size| shaper.measure(text, slot, size, None, true),
                )
            }
            Some(Widget::RadioButton {
                name,
                style,
                progress,
            }) => add_radio_button(
                target.elements,
                regions,
                local,
                drawn,
                clip,
                name,
                style,
                *progress,
                self.scale,
            ),
            Some(Widget::CheckBox {
                name,
                style,
                progress,
            }) => add_check_box(
                target.elements,
                regions,
                local,
                drawn,
                clip,
                name,
                style,
                *progress,
                self.scale,
            ),
            Some(Widget::Switch {
                name,
                style,
                progress,
                position,
            }) => add_switch(
                target.elements,
                regions,
                local,
                drawn,
                clip,
                name,
                style,
                *progress,
                *position,
                self.scale,
            ),
            Some(Widget::NumericSlideRail { name, style }) => add_numeric_slide_rail(
                target.elements,
                regions,
                local,
                drawn,
                clip,
                name,
                style,
                self.scale,
            ),
            Some(Widget::LoadingBar { style, value }) => {
                loading_bar::add(target.elements, local, *style, *value)
            }
            Some(Widget::ButtonSlideRail {
                name,
                style,
                position,
            }) => button_slide_rail::add(
                target.elements,
                regions,
                local,
                drawn,
                clip,
                name,
                style,
                *position,
                self.scale,
                &mut |text, slot, size| shaper.measure(text, slot, size, None, true),
            ),
            Some(Widget::DropDownButton {
                name,
                style,
                editor,
                geometry,
                focused,
                caret_visible,
            }) => add_drop_down_button(
                target.elements,
                regions,
                local,
                drawn,
                clip,
                name,
                style,
                editor.as_ref(),
                geometry.as_ref(),
                *focused,
                *caret_visible,
                shaper,
                self.scale,
            ),
            Some(Widget::ListBox {
                name,
                items,
                style,
                state,
                prebuilt,
            }) => {
                let box_drawn = (drawn.0 + local.x, drawn.1 + local.y);
                let pointer = self
                    .pointer
                    .map(|(x, y)| (x - box_drawn.0, y - box_drawn.1));
                list_box::build(
                    target.elements,
                    regions,
                    local,
                    drawn,
                    clip,
                    list_box::ListBoxInput {
                        name,
                        items,
                        style: *style,
                        prebuilt: prebuilt.as_deref(),
                    },
                    pointer,
                    state.clone(),
                    &mut |text, slot, size| shaper.measure(text, slot, size, None, true),
                );
                if let Some(Element::ListBox(list)) = target.elements.last() {
                    push_scroll_targets(
                        scroll_targets,
                        name,
                        (box_drawn.0, box_drawn.1, local.width, local.height),
                        list,
                        Some((state.scroll.clone(), style.row_stride())),
                        Some((state.h_scroll.clone(), 30.0)),
                    );
                }
            }
            Some(Widget::TileGrid {
                name,
                style,
                items,
                geometry,
            }) => tile_grid::add(
                target.elements,
                regions,
                local,
                drawn,
                clip,
                name,
                style,
                items,
                geometry,
                self.pointer,
                self.scale,
                &mut |text, slot, size| shaper.measure(text, slot, size, None, true),
            ),
            Some(Widget::TextList {
                name,
                items,
                query,
                sort,
                style,
                state,
            }) => {
                text_list::build(
                    target.elements,
                    regions,
                    name,
                    items,
                    query,
                    *sort,
                    *style,
                    state.clone(),
                    local,
                    drawn,
                    clip,
                    self.pointer,
                    &mut |text, slot, size| shaper.measure(text, slot, size, None, true),
                );
                if let Some(Element::ListBox(list)) = target.elements.last() {
                    let area = (
                        drawn.0 + local.x,
                        drawn.1 + local.y,
                        local.width,
                        local.height,
                    );
                    push_scroll_targets(
                        scroll_targets,
                        name,
                        area,
                        list,
                        Some((state.scroll.clone(), style.stride())),
                        Some((state.h_scroll.clone(), 30.0)),
                    );
                }
            }
            Some(Widget::SelfDrawnTextEdit {
                name,
                editor,
                geometry,
                style,
                multiline,
                focused,
                caret_visible,
            }) => {
                // `rect` 是布局坐标（滚动容器里是内容坐标）；几何 / 命中 / 滚动条
                // 都要用窗口坐标，否则滚过外层页面后点击和滑块都会错位。
                let screen = Rect::new(
                    drawn.0 + local.x,
                    drawn.1 + local.y,
                    local.width,
                    local.height,
                );
                text_edit::add_self_drawn(
                    target.elements,
                    screen,
                    local,
                    editor,
                    geometry,
                    style,
                    *multiline,
                    *focused,
                    *caret_visible,
                    self.scale,
                    shaper,
                );
                text_edit::push_scroll_target(scroll_targets, name, screen, geometry, *multiline);
                push_region(
                    regions,
                    name,
                    HitShape::Rect(HitRect::new(local.x, local.y, local.width, local.height)),
                    drawn,
                    clip,
                );
            }
            Some(Widget::TitleBar { style }) => {
                title_bar::add_background(target.elements, local, style)
            }
            Some(Widget::IconButton {
                name,
                svg,
                glyph,
                style,
            }) => title_bar::add_icon_button(
                target.elements,
                regions,
                local,
                self.scale,
                drawn,
                clip,
                name,
                svg,
                *glyph,
                style,
                self.pointer,
            ),
            Some(Widget::HitSurface { name, handlers }) => {
                let shape =
                    HitShape::Rect(HitRect::new(local.x, local.y, local.width, local.height));
                let shape = shift_shape(shape, drawn);
                if let Some(shape) = clip_shape(shape, clip) {
                    let mut region = Region::new(name, shape, false);
                    region.handlers.extend(handlers.iter().cloned());
                    regions.push(region);
                }
            }
            Some(Widget::Clip { panel, opacity }) => {
                let content_clip =
                    intersect_rect(clip, Rect::new(rect.x, rect.y, rect.width, rect.height));
                // 完全落在裁剪区外时不能退化成“不裁剪”，否则子元素会整片漏出来。
                let Some(content_clip) = content_clip else {
                    return;
                };
                let panel_index = panel.or(target.panel);
                // 自绘面板是文档里唯一能把子元素挡在矩形内的结构，文本宿主也靠它拿 clip。
                let mut clip_panel = cloud_ui_render::SelfDrawingPanel {
                    x: local.x,
                    y: local.y,
                    width: rect.width,
                    height: rect.height,
                    clip: true,
                    opacity: *opacity,
                    draw: Vec::new(),
                    children: Vec::new(),
                    regions: Vec::new(),
                };
                {
                    let mut child_target = Target {
                        elements: &mut clip_panel.children,
                        origin: (rect.x, rect.y),
                        drawn: (drawn.0 + local.x, drawn.1 + local.y),
                        clip: Some(content_clip),
                        panel: panel_index,
                        suppress_text_hosts: target.suppress_text_hosts || *opacity < 255,
                    };
                    for child in &self.tree.nodes[id].children {
                        self.emit(
                            *child,
                            result,
                            &mut child_target,
                            regions,
                            scroll_targets,
                            shaper,
                            pages,
                        );
                    }
                }
                target.elements.push(Element::SelfDrawingPanel(clip_panel));
                return;
            }
            Some(Widget::Container | Widget::Spacer) | None => {}
        }

        for child in &self.tree.nodes[id].children {
            self.emit(
                *child,
                result,
                target,
                regions,
                scroll_targets,
                shaper,
                pages,
            );
        }
    }

    /// 子树里最靠下的矩形底边（绝对坐标）。
    fn subtree_bottom(&self, id: NodeId, result: &LayoutResult) -> f32 {
        let mut bottom = result.rect(id).map_or(0.0, Rect::bottom);
        for child in &self.tree.nodes[id].children {
            bottom = bottom.max(self.subtree_bottom(*child, result));
        }
        bottom
    }
}

/// 把面板 / 控件内的矩形平移到文档坐标。
fn origin_add(origin: (f32, f32), rect: (f32, f32, f32, f32)) -> (f32, f32, f32, f32) {
    (origin.0 + rect.0, origin.1 + rect.1, rect.2, rect.3)
}

/// 把列表盒上的滚动条登记到文档：几何换算成**绝对文档坐标**，偏移句柄原样带过去。
///
/// 只有滚动条真的显示时才登记，所以窗口壳按指针命中就能判断「这里可以滚」。
fn push_scroll_targets(
    targets: &mut Vec<ScrollTarget>,
    name: &str,
    area: (f32, f32, f32, f32),
    list: &ListBox,
    vertical: Option<(ScrollHandle, f32)>,
    horizontal: Option<(ScrollHandle, f32)>,
) {
    if let Some((handle, step)) = vertical
        && list.scrollbar_visible()
    {
        let (tx, ty, tw, th) = list.track_rect();
        let (hx, hy, hw, hh) = list.thumb_rect();
        targets.push(ScrollTarget {
            name: name.to_owned(),
            axis: ScrollAxis::Vertical,
            area,
            track: (area.0 + tx, area.1 + ty, tw, th),
            thumb: (area.0 + hx, area.1 + hy, hw, hh),
            max: list.max_scroll_px(),
            step,
            smooth: true,
            handle,
        });
    }
    if let Some((handle, step)) = horizontal
        && list.h_scrollbar_visible()
    {
        let (tx, ty, tw, th) = list.h_track_rect();
        let (hx, hy, hw, hh) = list.h_thumb_rect();
        targets.push(ScrollTarget {
            name: name.to_owned(),
            axis: ScrollAxis::Horizontal,
            area,
            track: (area.0 + tx, area.1 + ty, tw, th),
            thumb: (area.0 + hx, area.1 + hy, hw, hh),
            max: list.max_h_scroll_px(),
            step,
            smooth: false,
            handle,
        });
    }
}

struct MeasureAdapter<'a> {
    widgets: &'a HashMap<NodeId, Widget>,
    tree: &'a PageTree,
    shaper: &'a mut dyn TextShaper,
    scale: f32,
}

impl Measure for MeasureAdapter<'_> {
    fn measure(&mut self, node: NodeId, constraints: Constraints) -> Size {
        let Some(widget) = self.widgets.get(&node) else {
            return Size::ZERO;
        };
        match widget {
            Widget::Label { text, style } => {
                let (width, height) = self.shaper.measure(
                    text,
                    style.slot,
                    style.size,
                    style.family.as_deref(),
                    true,
                );
                Size::new(
                    width.min(constraints.max_width),
                    height.min(constraints.max_height),
                )
            }
            Widget::TextBlock { text, style } => {
                if !style.auto_text_wrapping && style.max_lines == 0 {
                    let (width, height) = self.shaper.measure(
                        text,
                        style.slot,
                        style.size,
                        style.family.as_deref(),
                        true,
                    );
                    return Size::new(
                        width.min(constraints.max_width),
                        height.min(constraints.max_height),
                    );
                }
                let wrap_width = if style.auto_text_wrapping {
                    match self.tree.nodes[node].width {
                        SizeSpec::Fixed(width) => width,
                        SizeSpec::Percent(ratio) => constraints.max_width * ratio,
                        SizeSpec::Auto => constraints.max_width,
                    }
                    .min(constraints.max_width)
                } else {
                    f32::INFINITY
                };
                let (_, line_height) = self.shaper.measure(
                    "国",
                    style.slot,
                    style.size,
                    style.family.as_deref(),
                    true,
                );
                let mut measure_line = |line: &str| {
                    self.shaper
                        .measure(line, style.slot, style.size, style.family.as_deref(), true)
                        .0
                };
                let lines = cloud_ui_render::wrap_text_limited(
                    text,
                    wrap_width,
                    style.max_lines,
                    style.ellipsis,
                    &mut measure_line,
                );
                let spacing = style.line_spacing.max(-line_height + 1.0);
                let height = lines.len() as f32 * line_height
                    + lines.len().saturating_sub(1) as f32 * spacing;
                let width = if style.auto_text_wrapping && wrap_width.is_finite() {
                    wrap_width
                } else {
                    let mut measure_line = |line: &str| {
                        self.shaper
                            .measure(line, style.slot, style.size, None, true)
                            .0
                    };
                    lines
                        .iter()
                        .map(|line| measure_line(line))
                        .fold(0.0_f32, f32::max)
                };
                Size::new(
                    width.min(constraints.max_width),
                    height.min(constraints.max_height),
                )
            }
            Widget::Button { text, style, .. } => {
                let (width, height) = self
                    .shaper
                    .measure(text, style.slot, style.size, None, true);
                Size::new(
                    (width + style.padding_x * 2.0).min(constraints.max_width),
                    style.height.min(constraints.max_height).max(height),
                )
            }
            Widget::RadioButton { style, .. } => {
                let size = style.diameter / self.scale;
                Size::new(
                    size.min(constraints.max_width),
                    size.min(constraints.max_height),
                )
            }
            Widget::CheckBox { style, .. } => {
                let size = style.size / self.scale;
                Size::new(
                    size.min(constraints.max_width),
                    size.min(constraints.max_height),
                )
            }
            Widget::Switch { style, .. } => Size::new(
                (style.width() / self.scale).min(constraints.max_width),
                (style.height / self.scale).min(constraints.max_height),
            ),
            Widget::NumericSlideRail { style, .. } => Size::new(
                (style.width / self.scale).min(constraints.max_width),
                (SLIDE_RAIL_THUMB_SIZE / self.scale).min(constraints.max_height),
            ),
            Widget::LoadingBar { .. } => Size::new(
                loading_bar::DEFAULT_WIDTH.min(constraints.max_width),
                loading_bar::DEFAULT_HEIGHT.min(constraints.max_height),
            ),
            Widget::ButtonSlideRail { style, .. } => Size::new(
                style.width.min(constraints.max_width),
                style.height.min(constraints.max_height),
            ),
            Widget::DropDownButton { style, .. } => Size::new(
                style.width.max(0.0).min(constraints.max_width),
                style.height.max(0.0).min(constraints.max_height),
            ),
            Widget::Image { image } => Size::new(
                (image.width() as f32 / self.scale).min(constraints.max_width),
                (image.height() as f32 / self.scale).min(constraints.max_height),
            ),
            Widget::ListBox { style, .. } => list_box::measure(style, constraints),
            Widget::TextList {
                items,
                query,
                sort,
                style,
                ..
            } => text_list::measure(
                items,
                query,
                *sort,
                style,
                constraints,
                &mut |text, slot, size| self.shaper.measure(text, slot, size, None, true),
            ),
            Widget::SelfDrawnTextEdit {
                style, multiline, ..
            } => text_edit::measure(style, constraints, *multiline, self.scale, self.shaper),
            Widget::IconButton { style, .. } => title_bar::measure_icon(style, constraints),
            Widget::ScrollablePage { style, .. } => Size::new(
                constraints.max_width,
                style.height.min(constraints.max_height),
            ),
            Widget::TitleBar { .. }
            | Widget::Panel { .. }
            | Widget::Container
            | Widget::Clip { .. }
            | Widget::Spacer => Size::ZERO,
            Widget::HitSurface { .. }
            | Widget::SelfDrawingPanel { .. }
            | Widget::Basket { .. }
            | Widget::TileGrid { .. } => Size::new(constraints.max_width, constraints.max_height),
        }
    }
}

/// 系统 DPI 缩放；非 Windows 固定 1.0。
fn system_scale() -> f32 {
    #[cfg(windows)]
    {
        unsafe { windows::Win32::UI::HiDpi::GetDpiForSystem() as f32 / 96.0 }
    }
    #[cfg(not(windows))]
    {
        1.0
    }
}

fn add_panel(elements: &mut Vec<Element>, rect: Rect, style: &PanelStyle, scale: f32) {
    let scale = if scale > 0.0 { scale } else { 1.0 };
    // 面板底色与边框一起吸附到物理像素：直边正好落在整像素上，圆角仍保留抗锯齿。
    let snap = |value: f32| (value * scale).round() / scale;
    let left = snap(rect.x);
    let top = snap(rect.y);
    let right = snap(rect.x + rect.width);
    let bottom = snap(rect.y + rect.height);
    let rect = Rect::new(left, top, (right - left).max(0.0), (bottom - top).max(0.0));
    elements.push(Element::Rect {
        x: rect.x,
        y: rect.y,
        width: rect.width,
        height: rect.height,
        radius: style.radius,
        color: style.background,
    });
    if style.border_width > 0.0 {
        let thickness = border_points(style.border_width, scale);
        let commands = ring_path(
            rect.x,
            rect.y,
            rect.width,
            rect.height,
            style.radius,
            thickness,
        );
        if !commands.is_empty() {
            elements.push(Element::Path {
                commands,
                color: style.border_color,
            });
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn add_self_drawing_panel<F>(
    elements: &mut Vec<Element>,
    regions: &mut Vec<Region>,
    rect: Rect,
    drawn: (f32, f32),
    clip: Option<Rect>,
    name: &str,
    style: &SelfDrawingPanelStyle,
    draw: &self_drawing_panel::SelfDrawingPanelDraw,
    pointer: Option<(f32, f32)>,
    scale: f32,
    measure: &mut F,
) where
    F: FnMut(&str, FontSlot, f32) -> (f32, f32),
{
    let origin = (drawn.0 + rect.x, drawn.1 + rect.y);
    let local_pointer = pointer.map(|(x, y)| (x - origin.0, y - origin.1));
    let mut children = Vec::new();
    let mut local_regions = Vec::new();
    {
        let mut panel = SelfDrawingPanelContext::new(
            name,
            rect.width,
            rect.height,
            local_pointer,
            scale,
            &mut children,
            &mut local_regions,
            measure,
        );
        draw.call(&mut panel);
    }

    let mut panel = cloud_ui_render::SelfDrawingPanel {
        x: rect.x,
        y: rect.y,
        width: rect.width,
        height: rect.height,
        clip: true,
        opacity: 255,
        draw: Vec::new(),
        children,
        regions: Vec::new(),
    };
    if let Some(color) = style.background {
        panel.draw.push(Element::Rect {
            x: 0.0,
            y: 0.0,
            width: rect.width,
            height: rect.height,
            radius: style.radius,
            color,
        });
    }
    elements.push(Element::SelfDrawingPanel(panel));

    for mut region in local_regions {
        region.shape = shift_shape(region.shape, origin);
        region.combined = region
            .combined
            .into_iter()
            .map(|shape| shift_shape(shape, origin))
            .collect();
        region.pruned = region
            .pruned
            .into_iter()
            .map(|shape| shift_shape(shape, origin))
            .collect();
        if let Some(shape) = clip_shape(region.shape.clone(), clip) {
            region.shape = shape;
            regions.push(region);
        }
    }
}

/// 单行省略号标签：超出 `rect.width` 的部分换成「…」。
///
/// 用 `TextBlock` 的「自动换行 + 只留一行 + 省略号」组合做截断，量宽与绘制都走同一条
/// `wrap_text_limited` 路径，和布局阶段算出的宽度一致。
fn add_ellipsis_label(elements: &mut Vec<Element>, rect: Rect, text: &str, style: &LabelStyle) {
    elements.push(Element::TextBlock(cloud_ui_render::TextBlock {
        x: rect.x,
        y: rect.y,
        size: style.size,
        slot: style.slot,
        family: style.family.clone(),
        weight: style.weight,
        italic: style.italic,
        line_spacing: 0.0,
        color: style.color,
        text: text.to_owned(),
        width: rect.width.max(0.0),
        auto_text_wrapping: true,
        max_lines: 1,
        ellipsis: true,
    }));
}

fn add_label(elements: &mut Vec<Element>, rect: Rect, text: &str, style: &LabelStyle) {
    if style.weight != 400 {
        elements.push(Element::StyledText {
            x: rect.x,
            y: rect.y,
            text: text.to_owned(),
            size: style.size,
            line_height: style.size * 1.25,
            family: style.family.clone(),
            color: style.color,
            italic: style.italic,
            strike: false,
            underline: false,
            weight: style.weight,
            gamma: 1.0,
        });
        return;
    }
    elements.push(Element::Text {
        x: rect.x,
        y: rect.y,
        text: text.to_owned(),
        size: style.size,
        slot: style.slot,
        family: style.family.clone(),
        ligatures: true,
        color: style.color,
        italic: style.italic,
    });
}

fn add_text_block(elements: &mut Vec<Element>, rect: Rect, text: &str, style: &TextBlockStyle) {
    elements.push(Element::TextBlock(cloud_ui_render::TextBlock {
        x: rect.x,
        y: rect.y,
        size: style.size,
        slot: style.slot,
        family: style.family.clone(),
        weight: style.weight,
        italic: style.italic,
        line_spacing: style.line_spacing,
        color: style.color,
        text: text.to_owned(),
        width: rect.width,
        auto_text_wrapping: style.auto_text_wrapping,
        max_lines: style.max_lines,
        ellipsis: style.ellipsis,
    }));
}

/// 把按钮矩形对齐到物理像素，并返回内缩 1 物理像素的填充框；边框粗细因此保持一致。
fn button_aligned_rects(rect: Rect, scale: f32) -> (Rect, Rect) {
    let scale = if scale > 0.0 { scale } else { 1.0 };
    let snap = |value: f32| (value * scale).round() / scale;
    let left = snap(rect.x);
    let top = snap(rect.y);
    let right = snap(rect.x + rect.width);
    let bottom = snap(rect.y + rect.height);
    let outer = Rect::new(left, top, (right - left).max(0.0), (bottom - top).max(0.0));
    let inset = border_points(1.0, scale);
    let inner = Rect::new(
        outer.x + inset,
        outer.y + inset,
        (outer.width - inset * 2.0).max(0.0),
        (outer.height - inset * 2.0).max(0.0),
    );
    (outer, inner)
}

#[allow(clippy::too_many_arguments)]
fn add_button<F>(
    elements: &mut Vec<Element>,
    regions: &mut Vec<Region>,
    rect: Rect,
    scale: f32,
    drawn: (f32, f32),
    clip: Option<Rect>,
    hovered: bool,
    name: &str,
    text: &str,
    style: &ButtonStyle,
    measure: &mut F,
) where
    F: FnMut(&str, FontSlot, f32) -> (f32, f32),
{
    let progress = if style.enabled {
        hover_progress(name, hovered)
    } else {
        0.0
    };
    let (background, color, border) = if style.enabled {
        (
            lerp_color(style.background, style.hover_background, progress),
            lerp_color(style.color, style.hover_color, progress),
            lerp_color(style.border_color, style.hover_border_color, progress),
        )
    } else {
        (
            disabled_color(style.background),
            disabled_color(style.color),
            disabled_color(style.border_color),
        )
    };
    let (outer, inner) = button_aligned_rects(rect, scale);
    if border.a > 0 {
        // 先铺边框色，再叠一层内缩的填充；透明填充也能只留一圈边。
        elements.push(Element::Rect {
            x: outer.x,
            y: outer.y,
            width: outer.width,
            height: outer.height,
            radius: style.radius,
            color: border,
        });
        let inset = inner.x - outer.x;
        elements.push(Element::Rect {
            x: inner.x,
            y: inner.y,
            width: inner.width,
            height: inner.height,
            radius: (style.radius - inset).max(0.0),
            color: background,
        });
    } else {
        elements.push(Element::Rect {
            x: outer.x,
            y: outer.y,
            width: outer.width,
            height: outer.height,
            radius: style.radius,
            color: background,
        });
    }
    let (text_width, text_height) = measure(text, style.slot, style.size);
    elements.push(Element::Text {
        x: rect.x + (rect.width - text_width).max(0.0) / 2.0,
        y: rect.y + (rect.height - text_height).max(0.0) / 2.0,
        text: text.to_owned(),
        size: style.size,
        slot: style.slot,
        family: None,
        ligatures: true,
        color,
        italic: false,
    });
    let mut region = Region::new(
        name,
        HitShape::RoundRect {
            x: rect.x,
            y: rect.y,
            width: rect.width,
            height: rect.height,
            radius: style.radius,
        },
        false,
    );
    if !style.enabled {
        region.handlers.push(("disabled".to_owned(), String::new()));
    }
    let shape = shift_shape(region.shape, drawn);
    if let Some(shape) = clip_shape(shape, clip) {
        region.shape = shape;
        regions.push(region);
    }
}

#[allow(clippy::too_many_arguments)]
fn add_radio_button(
    elements: &mut Vec<Element>,
    regions: &mut Vec<Region>,
    rect: Rect,
    drawn: (f32, f32),
    clip: Option<Rect>,
    name: &str,
    style: &RadioButtonStyle,
    progress: f32,
    scale: f32,
) {
    // `style.diameter` 是物理像素；这里换成点，边框固定 1 px、填充差固定 6 px。
    let diameter = (style.diameter / scale).max(8.0 / scale);
    let radius = diameter / 2.0;
    let cx = rect.x + radius;
    let cy = rect.y + radius;
    let border = 1.0 / scale;
    let fill_gap = 6.0 / scale;
    let fore = if style.enabled {
        style.fore_color
    } else {
        disabled_color(style.fore_color)
    };
    let back = if style.enabled {
        style.back_color
    } else {
        disabled_color(style.back_color)
    };
    // 外圈是边框色，内圈是区域底色；选中时再叠一个比边框直径小 6 物理像素的填充圆。
    elements.push(Element::Circle {
        cx,
        cy,
        radius,
        color: fore,
    });
    elements.push(Element::Circle {
        cx,
        cy,
        radius: (radius - border).max(0.0),
        color: back,
    });
    if progress > 0.0 {
        let alpha = (fore.a as f32 * progress).round().clamp(0.0, 255.0) as u8;
        elements.push(Element::Circle {
            cx,
            cy,
            radius: (((diameter - fill_gap) / 2.0).max(0.0)) * progress,
            color: Color::rgba(fore.r, fore.g, fore.b, alpha),
        });
    }
    let shape = shift_shape(HitShape::Circle { cx, cy, radius }, drawn);
    if let Some(shape) = clip_shape(shape, clip) {
        let mut region = Region::new(name, shape, false);
        region
            .handlers
            .push(("radio_changed".to_owned(), style.group.clone()));
        region.handlers.push((
            "radio_value".to_owned(),
            if style.value { "true" } else { "false" }.to_owned(),
        ));
        if !style.enabled {
            region.handlers.push(("disabled".to_owned(), String::new()));
        }
        regions.push(region);
    }
}

#[allow(clippy::too_many_arguments)]
fn add_check_box(
    elements: &mut Vec<Element>,
    regions: &mut Vec<Region>,
    rect: Rect,
    drawn: (f32, f32),
    clip: Option<Rect>,
    name: &str,
    style: &CheckBoxStyle,
    progress: f32,
    scale: f32,
) {
    // `style.size` / `radius` 是物理像素；这里换成点，边框固定 1 物理像素。
    //
    // 1px 边框必须落在设备像素上：布局给出半个像素的 x 时，边框会被抗锯齿摊到两列，
    // 加上圆角本来就是连续曲线，看起来会像左/右边弯掉。先吸附到设备像素网格再生成路径。
    let size = snap_length((style.size / scale).max(6.0 / scale), scale);
    let radius = (style.radius / scale).clamp(0.0, size * 0.5);
    let border = (1.0 / scale).min(size * 0.5);
    let progress = progress.clamp(0.0, 1.0);
    let x = snap_local(rect.x, drawn.0, scale);
    let y = snap_local(rect.y, drawn.1, scale);
    let fore = if style.enabled {
        style.fore_color
    } else {
        disabled_color(style.fore_color)
    };
    let back = if style.enabled {
        style.back_color
    } else {
        disabled_color(style.back_color)
    };
    let line = if style.enabled {
        style.line_color
    } else {
        disabled_color(style.line_color)
    };

    let outer = squircle_path(x, y, size, size, radius);
    elements.push(Element::Path {
        commands: outer,
        color: fore,
    });

    if style.value && progress >= 1.0 {
        // 动画完成：整块只画一次 fore_color，避免内圈 / 填充交界处的抗锯齿暗缝。
        elements.push(Element::Path {
            commands: check_mark_path(x, y, size, style.check_thickness / scale),
            color: line,
        });
    } else {
        // 未选中（或动画中）先铺区域底色，再用一块从中心长出来的填充盖上去。
        let inner = squircle_path(
            x + border,
            y + border,
            size - border * 2.0,
            size - border * 2.0,
            (radius - border).max(0.0),
        );
        elements.push(Element::Path {
            commands: inner,
            color: back,
        });

        if progress > 0.0 {
            let fill_size = size * progress;
            let fill = squircle_path(
                x + (size - fill_size) * 0.5,
                y + (size - fill_size) * 0.5,
                fill_size,
                fill_size,
                radius * progress,
            );
            elements.push(Element::Path {
                commands: fill,
                color: fade(fore, progress),
            });
            elements.push(Element::Path {
                commands: check_mark_path(x, y, size, style.check_thickness / scale),
                color: fade(line, progress),
            });
        }
    }

    let shape = shift_shape(
        HitShape::RoundRect {
            x,
            y,
            width: size,
            height: size,
            radius,
        },
        drawn,
    );
    if let Some(shape) = clip_shape(shape, clip) {
        let mut region = Region::new(name, shape, false);
        region.handlers.push((
            "check_box_value".to_owned(),
            if style.value { "true" } else { "false" }.to_owned(),
        ));
        if !style.enabled {
            region.handlers.push(("disabled".to_owned(), String::new()));
        }
        regions.push(region);
    }
}

#[allow(clippy::too_many_arguments)]
fn add_switch(
    elements: &mut Vec<Element>,
    regions: &mut Vec<Region>,
    rect: Rect,
    drawn: (f32, f32),
    clip: Option<Rect>,
    name: &str,
    style: &SwitchStyle,
    progress: f32,
    position: f32,
    scale: f32,
) {
    // 尺寸、边框、滑块内边距都是物理像素；先吸附到设备像素网格，避免 1px 边框发虚。
    let width = snap_length((style.width() / scale).max(2.0 / scale), scale);
    let height = snap_length((style.height / scale).max(2.0 / scale), scale);
    let x = snap_local(rect.x, drawn.0, scale);
    let y = snap_local(rect.y, drawn.1, scale);
    let radius = height / 2.0;
    let border = (1.0 / scale).min(height / 2.0);
    let thumb_radius = ((height - SWITCH_THUMB_GAP / scale) / 2.0).max(0.0);
    let progress = progress.clamp(0.0, 1.0);
    let position = position.clamp(0.0, 1.0);
    let border_color = if style.enabled {
        style.border_color
    } else {
        disabled_color(style.border_color)
    };
    let back_color = if style.enabled {
        style.back_color
    } else {
        disabled_color(style.back_color)
    };
    let fill_color = if style.enabled {
        style.fill_color
    } else {
        disabled_color(style.fill_color)
    };
    let on_slider_color = if style.enabled {
        style.on_slider_color
    } else {
        disabled_color(style.on_slider_color)
    };
    let off_slider_color = if style.enabled {
        style.off_slider_color
    } else {
        disabled_color(style.off_slider_color)
    };

    // 外圈胶囊永远是边框色。
    elements.push(Element::Rect {
        x,
        y,
        width,
        height,
        radius,
        color: border_color,
    });
    let inner_x = x + border;
    let inner_y = y + border;
    let inner_width = (width - border * 2.0).max(0.0);
    let inner_height = (height - border * 2.0).max(0.0);
    let inner_radius = ((height - border * 2.0) / 2.0).max(0.0);
    if progress >= 1.0 {
        // 填充完成时不再铺背景：填充色与边框色相同就只留外圈，不同就叠内圈。
        if fill_color != border_color {
            elements.push(Element::Rect {
                x: inner_x,
                y: inner_y,
                width: inner_width,
                height: inner_height,
                radius: inner_radius,
                color: fill_color,
            });
        }
    } else {
        elements.push(Element::Rect {
            x: inner_x,
            y: inner_y,
            width: inner_width,
            height: inner_height,
            radius: inner_radius,
            color: back_color,
        });
        if progress > 0.0 {
            elements.push(Element::Rect {
                x: inner_x,
                y: inner_y,
                width: inner_width,
                height: inner_height,
                radius: inner_radius,
                color: fade(fill_color, progress),
            });
        }
    }

    // 滑块在左右两个圆头中心之间平移；位置已经由 ease-out 算好阻尼。
    let left = x + radius;
    let right = x + width - radius;
    let thumb_cx = left + (right - left) * position;
    // 滑块颜色按方向做分量插值：false → true 是 off → on，true → false 是 on → off。
    let slider_color = if style.value {
        mix_color(off_slider_color, on_slider_color, progress)
    } else {
        mix_color(on_slider_color, off_slider_color, 1.0 - progress)
    };
    elements.push(Element::Circle {
        cx: thumb_cx,
        cy: y + height / 2.0,
        radius: thumb_radius,
        color: slider_color,
    });

    let shape = shift_shape(
        HitShape::RoundRect {
            x,
            y,
            width,
            height,
            radius,
        },
        drawn,
    );
    if let Some(shape) = clip_shape(shape, clip) {
        let mut region = Region::new(name, shape, false);
        region.handlers.push((
            "switch_value".to_owned(),
            if style.value { "true" } else { "false" }.to_owned(),
        ));
        if !style.enabled {
            region.handlers.push(("disabled".to_owned(), String::new()));
        }
        regions.push(region);
    }
}

#[allow(clippy::too_many_arguments)]
fn add_numeric_slide_rail(
    elements: &mut Vec<Element>,
    regions: &mut Vec<Region>,
    rect: Rect,
    drawn: (f32, f32),
    clip: Option<Rect>,
    name: &str,
    style: &NumericSlideRailStyle,
    scale: f32,
) {
    let width = snap_length((style.width / scale).max(2.0 / scale), scale);
    let x = snap_local(rect.x, drawn.0, scale);
    let y = snap_local(rect.y, drawn.1, scale);
    let thumb_radius = (SLIDE_RAIL_THUMB_SIZE / scale) / 2.0;
    let track_height = (SLIDE_RAIL_TRACK_HEIGHT / scale).min(thumb_radius * 2.0);
    let center_y = y + thumb_radius;
    let track_y = center_y - track_height / 2.0;
    let left = x + thumb_radius;
    let right = (x + width - thumb_radius).max(left);
    let minimum = style.minimum.min(style.maximum);
    let maximum = style.minimum.max(style.maximum);
    let value = style.value.clamp(minimum, maximum);
    let fraction = if maximum == minimum {
        0.0
    } else {
        ((value as f64 - minimum as f64) / (maximum as f64 - minimum as f64)) as f32
    };
    // 拖动期间用窗口壳给的连续位置，滑块跟手而不是按整数值跳动。
    let fraction = numeric_slide_rail_drag(name).unwrap_or(fraction);
    let center_x = left + (right - left) * fraction;
    let slot_color = if style.enabled {
        style.sliding_slot_color
    } else {
        disabled_color(style.sliding_slot_color)
    };
    let slider_color = if style.enabled {
        style.slider_color
    } else {
        // 滑轨的圆形滑块禁用时固定为 0xff888888（不透明中灰）。
        DISABLED_SLIDE_RAIL_THUMB
    };

    // 底层：极细的胶囊滑槽，垂直居中。
    elements.push(Element::Rect {
        x,
        y: track_y,
        width,
        height: track_height,
        radius: track_height / 2.0,
        color: slot_color,
    });
    // 顶层：圆形滑块。
    elements.push(Element::Circle {
        cx: center_x,
        cy: center_y,
        radius: thumb_radius,
        color: slider_color,
    });

    // 只有滑块有命中区域；拖动时窗口壳按这里登记的绝对 x 范围换算 0–1 的值。
    let shape = shift_shape(
        HitShape::Circle {
            cx: center_x,
            cy: center_y,
            radius: thumb_radius,
        },
        drawn,
    );
    if let Some(shape) = clip_shape(shape, clip) {
        let mut region = Region::new(name, shape, false);
        region.handlers.push((
            "slide_rail_track".to_owned(),
            format!(
                "{},{},{},{},{}",
                drawn.0 + left,
                drawn.0 + right,
                drawn.0 + center_x,
                minimum,
                maximum
            ),
        ));
        if !style.enabled {
            region.handlers.push(("disabled".to_owned(), String::new()));
        }
        regions.push(region);
    }
}

#[allow(clippy::too_many_arguments)]
fn add_drop_down_button(
    elements: &mut Vec<Element>,
    regions: &mut Vec<Region>,
    rect: Rect,
    drawn: (f32, f32),
    clip: Option<Rect>,
    name: &str,
    style: &DropDownButtonStyle,
    editor: Option<&Rc<RefCell<cloud_ui_text::Editor>>>,
    geometry: Option<&Rc<text_edit::TextGeometry>>,
    focused: bool,
    caret_visible: bool,
    shaper: &mut dyn TextShaper,
    scale: f32,
) {
    let width = snap_length(style.width.max(2.0 / scale), scale);
    let height = snap_length(style.height.max(2.0 / scale), scale);
    let x = snap_local(rect.x, drawn.0, scale);
    let y = snap_local(rect.y, drawn.1, scale);
    let radius = style.radius.clamp(0.0, height * 0.5);
    let pad = DROP_DOWN_TEXT_PADDING;
    let chevron_right = x + width - DROP_DOWN_CHEVRON_RIGHT_PADDING;
    let chevron_half = DROP_DOWN_CHEVRON_LENGTH / std::f32::consts::SQRT_2;
    let chevron_cx = chevron_right - chevron_half;
    let chevron_cy = y + height * 0.5;
    let text_right = chevron_cx - chevron_half - DROP_DOWN_CHEVRON_GAP;

    // 圆角矩形底色。
    elements.push(Element::Rect {
        x,
        y,
        width,
        height,
        radius,
        color: style.background,
    });

    // windowless edit 或标签，二选一。
    let edit_left = x + pad;
    let edit_height = height;
    let edit_style = TextEditStyle {
        height: edit_height,
        radius: 0.0,
        fill: Some(style.background),
        border: None,
        border_width: 0.0,
        text_color: Some(style.text_color),
        selection_background: None,
        selection_color: None,
        caret_color: None,
        size: style.size,
        font: FontSlot::Candidate,
        family: None,
        ligature: false,
        accessibility: text_edit::TextAccessibility::Full,
        placeholder: String::new(),
        max_length: None,
        text_type: TextType::PureText,
        integer_range: None,
        auto_line_wrap: false,
        line_spacing: 6,
        keep_selection_on_blur: false,
        opacity: 255,
        single_line_height: None,
    };
    // 自绘文字区在按钮内部左右各留 height/2 的矩形；标签也与它左对齐。
    let text_left = edit_left + edit_height * 0.5;
    let text_width = (text_right - text_left).max(0.0);
    let mut edit_area = None;
    if let (true, Some(editor), Some(geometry)) = (style.editable, editor, geometry) {
        // 自绘编辑：背景和箭头仍由按钮画，只把文字 / 选区 / 光标叠到文字区。
        let area = Rect::new(text_left, y, text_width, edit_height);
        let absolute = Rect::new(drawn.0 + text_left, drawn.1 + y, text_width, edit_height);
        text_edit::add_self_drawn_content(
            elements,
            absolute,
            area,
            editor,
            geometry,
            &edit_style,
            false,
            focused,
            caret_visible,
            scale,
            shaper,
        );
        edit_area = Some(cloud_ui_render::HitRect::new(
            text_left,
            y,
            text_width,
            edit_height,
        ));
    } else {
        let label = ellipsize(&style.text, text_width, style.size, shaper);
        let (_, text_height) = shaper.measure(&label, FontSlot::Candidate, style.size, None, true);
        elements.push(Element::Text {
            x: text_left,
            y: y + (edit_height - text_height).max(0.0) * 0.5,
            text: label,
            size: style.size,
            slot: FontSlot::Candidate,
            family: None,
            ligatures: true,
            color: style.text_color,
            italic: false,
        });
    }

    // 右侧两条等长、互相垂直、端点相接的直线；展开时朝上，收起时朝下。
    let apex_y = if style.expanded {
        chevron_cy - chevron_half * 0.5
    } else {
        chevron_cy + chevron_half * 0.5
    };
    let end_y = if style.expanded {
        chevron_cy + chevron_half * 0.5
    } else {
        chevron_cy - chevron_half * 0.5
    };
    let thickness = 1.0 / scale;
    for sign in [-1.0, 1.0] {
        elements.push(Element::Line {
            from: (chevron_cx, apex_y),
            to: (chevron_cx + sign * chevron_half, end_y),
            thickness,
            color: style.chevron_color,
        });
    }

    let shape = shift_shape(
        HitShape::RoundRect {
            x,
            y,
            width,
            height,
            radius,
        },
        drawn,
    );
    if style.enabled
        && let Some(shape) = clip_shape(shape, clip)
    {
        let mut region = Region::new(name, shape, false);
        if let Some(area) = edit_area {
            region.pruned.push(shift_shape(HitShape::Rect(area), drawn));
        }
        region.handlers.push((
            "drop_down_toggle".to_owned(),
            if style.expanded { "true" } else { "false" }.to_owned(),
        ));
        regions.push(region);
    }
}

/// 按可用宽度截断文本，末尾补省略号。
fn ellipsize(text: &str, max_width: f32, size: f32, shaper: &mut dyn TextShaper) -> String {
    let width = |text: &str, shaper: &mut dyn TextShaper| {
        shaper
            .measure(text, FontSlot::Candidate, size, None, true)
            .0
    };
    if width(text, shaper) <= max_width {
        return text.to_owned();
    }
    let ellipsis = "…";
    let ellipsis_width = width(ellipsis, shaper);
    let mut result = String::new();
    for ch in text.chars() {
        result.push(ch);
        if width(&result, shaper) + ellipsis_width > max_width {
            result.pop();
            break;
        }
    }
    result.push('…');
    result
}

/// 把物理像素边框宽度换算成点：正的宽度取整并至少 1 物理像素，不随 DPI 缩放。
pub(crate) fn border_points(pixels: f32, scale: f32) -> f32 {
    let width = pixels.max(0.0);
    if width <= 0.0 {
        return 0.0;
    }
    width.round().max(1.0) / scale.max(f32::EPSILON)
}

/// 把局部坐标吸附到设备像素网格；`drawn + local` 才是元素在文档里的绝对位置。
fn snap_local(local: f32, drawn: f32, scale: f32) -> f32 {
    ((drawn + local) * scale).round() / scale - drawn
}

/// 把长度吸附到整数设备像素。
fn snap_length(length: f32, scale: f32) -> f32 {
    (length * scale).round().max(1.0) / scale
}

/// 按亮度转成灰阶值。
fn luminance_gray(color: Color) -> u8 {
    (0.299 * color.r as f32 + 0.587 * color.g as f32 + 0.114 * color.b as f32)
        .round()
        .clamp(0.0, 255.0) as u8
}

/// 禁用态颜色：按亮度转成灰阶，并把不透明度压到一半。
pub(crate) fn disabled_color(color: Color) -> Color {
    let gray = luminance_gray(color);
    let alpha = (color.a as f32 * 0.5).round().clamp(0.0, 255.0) as u8;
    Color::rgba(gray, gray, gray, alpha)
}

/// 颜色线性插值；`t = 0` 取 `from`，`t = 1` 取 `to`。
///
/// 先按 alpha 预乘再插值。透明端一般是 `rgba(0, 0, 0, 0)`，直接插 RGB 会让中间帧带着黑色，
/// 淡入时先变暗再变亮（标题栏窗口按钮的悬停底色就是这样闪一下）；
/// 预乘后中间帧只有透明度在变，颜色始终是目标色。
pub(crate) fn lerp_color(from: Color, to: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    let from_alpha = from.a as f32 / 255.0;
    let to_alpha = to.a as f32 / 255.0;
    let alpha = from_alpha + (to_alpha - from_alpha) * t;
    let mix = |a: u8, b: u8| {
        let a = a as f32 * from_alpha;
        let b = b as f32 * to_alpha;
        let value = a + (b - a) * t;
        if alpha <= 0.0 {
            0.0
        } else {
            (value / alpha).clamp(0.0, 255.0)
        }
    };
    Color::rgba(
        mix(from.r, to.r).round() as u8,
        mix(from.g, to.g).round() as u8,
        mix(from.b, to.b).round() as u8,
        (alpha * 255.0).round() as u8,
    )
}

fn disabled_label_style(enabled: bool, style: LabelStyle) -> LabelStyle {
    if enabled {
        style
    } else {
        LabelStyle {
            color: disabled_color(style.color),
            ..style
        }
    }
}

/// 按进度淡化颜色（保留原 alpha）。
fn fade(color: Color, progress: f32) -> Color {
    let alpha = (color.a as f32 * progress.clamp(0.0, 1.0)).round() as u8;
    Color::rgba(color.r, color.g, color.b, alpha)
}

/// 按进度对 R / G / B / A 四个分量分别做线性插值。
fn mix_color(from: Color, to: Color, progress: f32) -> Color {
    let progress = progress.clamp(0.0, 1.0);
    let component = |a: u8, b: u8| -> u8 {
        let a = a as f32;
        let b = b as f32;
        (a + (b - a) * progress).round().clamp(0.0, 255.0) as u8
    };
    Color::rgba(
        component(from.r, to.r),
        component(from.g, to.g),
        component(from.b, to.b),
        component(from.a, to.a),
    )
}

/// 连续曲率的圆角矩形：四角是超椭圆象限，在切点处曲率为 0，与直边平滑相接。
///
/// `radius` 是**视觉圆角**：45° 处的切角与半径相同的圆弧一致。超椭圆在同样角区里比圆弧
/// 更“鼓”，所以实际角区沿直边延伸到 `radius × 1.84`，再靠连续曲率把直边揉进角里；
/// 直接把角区取成 `radius` 会让 3px 的角只裁掉不到 1 个像素，看起来仍是个方块。
/// 圆角矩形描边：外圈 + 反向内圈，非零填充下得到一圈线。
pub(crate) fn ring_path(
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    radius: f32,
    thickness: f32,
) -> Vec<PathCommand> {
    let thickness = thickness.max(0.0).min(width.min(height) * 0.5);
    if thickness <= f32::EPSILON || width <= 0.0 || height <= 0.0 {
        return Vec::new();
    }
    let mut commands = squircle_path(x, y, width, height, radius);
    commands.extend(reverse_path(squircle_path(
        x + thickness,
        y + thickness,
        (width - thickness * 2.0).max(0.0),
        (height - thickness * 2.0).max(0.0),
        (radius - thickness).max(0.0),
    )));
    commands
}

/// 把只含 `MoveTo` / `LineTo` / `Close` 的多边形反向，用来挖出边框内孔。
pub(crate) fn reverse_path(mut commands: Vec<PathCommand>) -> Vec<PathCommand> {
    let _ = commands.pop();
    let mut points = Vec::with_capacity(commands.len());
    for command in commands {
        match command {
            PathCommand::MoveTo(x, y) | PathCommand::LineTo(x, y) => points.push((x, y)),
            _ => {}
        }
    }
    let Some(&(x, y)) = points.last() else {
        return Vec::new();
    };
    let mut reversed = Vec::with_capacity(points.len() + 1);
    reversed.push(PathCommand::MoveTo(x, y));
    for &(x, y) in points.iter().rev().skip(1) {
        reversed.push(PathCommand::LineTo(x, y));
    }
    reversed.push(PathCommand::Close);
    reversed
}

fn squircle_path(x: f32, y: f32, width: f32, height: f32, radius: f32) -> Vec<PathCommand> {
    let extent = (radius.max(0.0) * squircle_extent_scale()).min(width.min(height) * 0.5);
    let mut commands = Vec::with_capacity(SQUIRCLE_SEGMENTS * 4 + 6);
    if extent <= f32::EPSILON {
        commands.push(PathCommand::MoveTo(x, y));
        commands.push(PathCommand::LineTo(x + width, y));
        commands.push(PathCommand::LineTo(x + width, y + height));
        commands.push(PathCommand::LineTo(x, y + height));
        commands.push(PathCommand::Close);
        return commands;
    }

    let half_pi = std::f32::consts::FRAC_PI_2;
    commands.push(PathCommand::MoveTo(x + extent, y));
    commands.push(PathCommand::LineTo(x + width - extent, y));
    push_squircle_corner(
        &mut commands,
        (x + width - extent, y + extent),
        1.0,
        -1.0,
        extent,
        0.0,
        half_pi,
    );
    commands.push(PathCommand::LineTo(x + width, y + height - extent));
    push_squircle_corner(
        &mut commands,
        (x + width - extent, y + height - extent),
        1.0,
        1.0,
        extent,
        half_pi,
        0.0,
    );
    commands.push(PathCommand::LineTo(x + extent, y + height));
    push_squircle_corner(
        &mut commands,
        (x + extent, y + height - extent),
        -1.0,
        1.0,
        extent,
        0.0,
        half_pi,
    );
    commands.push(PathCommand::LineTo(x, y + extent));
    push_squircle_corner(
        &mut commands,
        (x + extent, y + extent),
        -1.0,
        -1.0,
        extent,
        half_pi,
        0.0,
    );
    commands.push(PathCommand::Close);
    commands
}

/// 让超椭圆在 45° 处的切角等于同半径圆弧所需的角区放大倍数。
fn squircle_extent_scale() -> f32 {
    // 圆弧：d = (√2 - 1) × radius；超椭圆：d = √2 × extent × (1 - 2^(-1/n))。
    let superellipse = std::f32::consts::SQRT_2 * (1.0 - 0.5_f32.powf(1.0 / SQUIRCLE_EXPONENT));
    (std::f32::consts::SQRT_2 - 1.0) / superellipse
}

/// 追加一个角的超椭圆象限；`(sx, sy)` 是从圆心指向角点的方向。
#[allow(clippy::too_many_arguments)]
fn push_squircle_corner(
    commands: &mut Vec<PathCommand>,
    center: (f32, f32),
    sx: f32,
    sy: f32,
    radius: f32,
    from: f32,
    to: f32,
) {
    for step in 1..=SQUIRCLE_SEGMENTS {
        let t = from + (to - from) * step as f32 / SQUIRCLE_SEGMENTS as f32;
        let u = t.sin().max(0.0).powf(2.0 / SQUIRCLE_EXPONENT);
        let v = t.cos().max(0.0).powf(2.0 / SQUIRCLE_EXPONENT);
        commands.push(PathCommand::LineTo(
            center.0 + sx * radius * u,
            center.1 + sy * radius * v,
        ));
    }
}

/// 对勾两段中心线的长度（相对边框边长）。
///
/// 短段约 `0.275 × size`、长段约 `0.425 × size`；18px 时约为 4.95px 与 7.65px。
const CHECK_SHORT: f32 = 0.275;
const CHECK_LONG: f32 = 0.425;

/// 对勾中心线的三个点：短段起点、拐点、长段终点；两段互相垂直，按外接框居中。
fn check_mark_points(x: f32, y: f32, size: f32) -> [(f32, f32); 3] {
    let unit = std::f32::consts::FRAC_1_SQRT_2;
    let short = size * CHECK_SHORT;
    let long = size * CHECK_LONG;
    let joint_x = x + size * 0.5 - (long - short) * 0.5 * unit;
    let joint_y = y + size * 0.5 + long * 0.5 * unit;
    [
        (joint_x - short * unit, joint_y - short * unit),
        (joint_x, joint_y),
        (joint_x + long * unit, joint_y - long * unit),
    ]
}

/// 对勾：两段互相垂直、端点相接的折线；按给定线宽描成一条闭合路径。
fn check_mark_path(x: f32, y: f32, size: f32, thickness: f32) -> Vec<PathCommand> {
    stroke_polyline(&check_mark_points(x, y, size), thickness)
}

/// 一条两段折线的描边轮廓（斜接，带平头端点）。
fn stroke_polyline(points: &[(f32, f32)], thickness: f32) -> Vec<PathCommand> {
    let (p0, p1, p2) = (points[0], points[1], points[2]);
    let half = (thickness * 0.5).max(0.0);
    let d01 = unit_vector(p0, p1);
    let d12 = unit_vector(p1, p2);
    let n01 = (-d01.1, d01.0);
    let n12 = (-d12.1, d12.0);
    let offset = |p: (f32, f32), n: (f32, f32), sign: f32| {
        (p.0 + n.0 * half * sign, p.1 + n.1 * half * sign)
    };

    let start_plus = offset(p0, n01, 1.0);
    let start_minus = offset(p0, n01, -1.0);
    let joint_plus = offset(p1, n01, 1.0);
    let joint_minus = offset(p1, n01, -1.0);
    let end_plus = offset(p2, n12, 1.0);
    let end_minus = offset(p2, n12, -1.0);
    let next_plus = offset(p1, n12, 1.0);
    let next_minus = offset(p1, n12, -1.0);

    let miter_plus = line_intersection(start_plus, d01, next_plus, d12).unwrap_or(joint_plus);
    let miter_minus = line_intersection(start_minus, d01, next_minus, d12).unwrap_or(joint_minus);

    vec![
        PathCommand::MoveTo(start_plus.0, start_plus.1),
        PathCommand::LineTo(miter_plus.0, miter_plus.1),
        PathCommand::LineTo(end_plus.0, end_plus.1),
        PathCommand::LineTo(end_minus.0, end_minus.1),
        PathCommand::LineTo(miter_minus.0, miter_minus.1),
        PathCommand::LineTo(start_minus.0, start_minus.1),
        PathCommand::Close,
    ]
}

fn unit_vector(from: (f32, f32), to: (f32, f32)) -> (f32, f32) {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let length = (dx * dx + dy * dy).sqrt();
    if length <= f32::EPSILON {
        (1.0, 0.0)
    } else {
        (dx / length, dy / length)
    }
}

/// 两条无限直线的交点；平行时返回 `None`。
fn line_intersection(
    a: (f32, f32),
    da: (f32, f32),
    b: (f32, f32),
    db: (f32, f32),
) -> Option<(f32, f32)> {
    let denominator = da.0 * db.1 - da.1 * db.0;
    if denominator.abs() <= f32::EPSILON {
        return None;
    }
    let t = ((b.0 - a.0) * db.1 - (b.1 - a.1) * db.0) / denominator;
    Some((a.0 + da.0 * t, a.1 + da.1 * t))
}

/// 把局部命中形状平移到文档坐标、按可见区域裁剪后写进 regions。
fn push_region(
    regions: &mut Vec<Region>,
    name: &str,
    shape: HitShape,
    drawn: (f32, f32),
    clip: Option<Rect>,
) {
    let shape = shift_shape(shape, drawn);
    if let Some(shape) = clip_shape(shape, clip) {
        regions.push(Region::new(name, shape, false));
    }
}

fn shift_shape(shape: HitShape, (dx, dy): (f32, f32)) -> HitShape {
    match shape {
        HitShape::Rect(rect) => HitShape::Rect(cloud_ui_render::HitRect::new(
            rect.x + dx,
            rect.y + dy,
            rect.width,
            rect.height,
        )),
        HitShape::RoundRect {
            x,
            y,
            width,
            height,
            radius,
        } => HitShape::RoundRect {
            x: x + dx,
            y: y + dy,
            width,
            height,
            radius,
        },
        HitShape::Circle { cx, cy, radius } => HitShape::Circle {
            cx: cx + dx,
            cy: cy + dy,
            radius,
        },
        HitShape::Segment {
            from,
            to,
            thickness,
        } => HitShape::Segment {
            from: (from.0 + dx, from.1 + dy),
            to: (to.0 + dx, to.1 + dy),
            thickness,
        },
        HitShape::Path { contours } => HitShape::Path {
            contours: contours
                .into_iter()
                .map(|contour| contour.into_iter().map(|(x, y)| (x + dx, y + dy)).collect())
                .collect(),
        },
    }
}

fn clip_shape(shape: HitShape, clip: Option<Rect>) -> Option<HitShape> {
    let Some(clip) = clip else {
        return Some(shape);
    };
    match shape {
        HitShape::Rect(rect) => {
            let x = rect.x.max(clip.x);
            let y = rect.y.max(clip.y);
            let right = (rect.x + rect.width).min(clip.right());
            let bottom = (rect.y + rect.height).min(clip.bottom());
            (right > x && bottom > y)
                .then(|| HitShape::Rect(cloud_ui_render::HitRect::new(x, y, right - x, bottom - y)))
        }
        HitShape::RoundRect {
            x,
            y,
            width,
            height,
            radius,
        } => {
            let left = x.max(clip.x);
            let top = y.max(clip.y);
            let right = (x + width).min(clip.right());
            let bottom = (y + height).min(clip.bottom());
            let width = right - left;
            let height = bottom - top;
            (width > 0.0 && height > 0.0).then(|| HitShape::RoundRect {
                x: left,
                y: top,
                width,
                height,
                radius: radius.min(width * 0.5).min(height * 0.5),
            })
        }
        other => Some(other),
    }
}

fn intersect_rect(outer: Option<Rect>, inner: Rect) -> Option<Rect> {
    let Some(outer) = outer else {
        return Some(inner);
    };
    let x = outer.x.max(inner.x);
    let y = outer.y.max(inner.y);
    let right = outer.right().min(inner.right());
    let bottom = outer.bottom().min(inner.bottom());
    (right > x && bottom > y).then(|| Rect::new(x, y, right - x, bottom - y))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试里常用的线段几何：(起点, 终点, 线宽)。
    type LineGeometry = ((f32, f32), (f32, f32), f32);

    fn measure(text: &str, _slot: FontSlot, size: f32) -> (f32, f32) {
        (text.chars().count() as f32 * size * 0.6, size * 1.25)
    }

    #[test]
    fn fading_in_from_transparent_keeps_the_target_color() {
        let visible = Color::rgb(196, 43, 28);
        for step in 1..10 {
            let mixed = lerp_color(Color::rgba(0, 0, 0, 0), visible, step as f32 / 10.0);
            assert_eq!(
                (mixed.r, mixed.g, mixed.b),
                (196, 43, 28),
                "透明度中间帧不该混进黑色（step={step}）"
            );
            assert!(mixed.a > 0 && mixed.a < 255);
        }
        let clear = lerp_color(Color::rgba(0, 0, 0, 0), visible, 0.0);
        assert_eq!(clear.a, 0);
        let full = lerp_color(Color::rgba(0, 0, 0, 0), visible, 1.0);
        assert_eq!((full.r, full.g, full.b, full.a), (196, 43, 28, 255));
    }

    #[test]
    fn opaque_hover_colors_still_interpolate_linearly() {
        let mixed = lerp_color(Color::rgb(245, 245, 247), Color::rgb(51, 153, 255), 0.5);
        assert_eq!((mixed.r, mixed.g, mixed.b, mixed.a), (148, 199, 251, 255));
    }

    #[test]
    fn stacks_labels_and_buttons_in_a_column() {
        let mut view = View::new(400.0, 300.0);
        view.column(StackStyle::padded(8.0, 16.0), |ui| {
            ui.label("标题", LabelStyle::title());
            ui.button("ok", "确定", ButtonStyle::default());
        });
        let document = view.build(measure);
        assert_eq!(
            document.elements.len(),
            3,
            "label + button rect + button text"
        );
        assert_eq!(document.regions.len(), 1);
        assert_eq!(document.regions[0].name, "ok");
        let label = &document.elements[0];
        let Element::Text { x, y, text, .. } = label else {
            panic!("第一项应是标题文字");
        };
        assert_eq!(text, "标题");
        assert!((*x - 16.0).abs() < 0.01);
        assert!((*y - 16.0).abs() < 0.01);
    }

    #[test]
    fn a_button_with_a_border_draws_the_ring_before_the_fill() {
        let style = ButtonStyle {
            background: Color::rgb(255, 255, 255),
            border_color: Color::rgb(10, 102, 216),
            ..ButtonStyle::default()
        };
        let mut view = View::new(200.0, 60.0);
        view.button("b", "OK", style);
        let document = view.build(measure);
        let rects: Vec<Color> = document
            .elements
            .iter()
            .filter_map(|element| match element {
                Element::Rect { color, .. } => Some(*color),
                _ => None,
            })
            .collect();
        assert_eq!(
            rects,
            [Color::rgb(10, 102, 216), Color::rgb(255, 255, 255)],
            "边框色先铺，填充色内缩盖在上面"
        );
    }

    #[test]
    fn button_border_is_one_physical_pixel_at_higher_dpi() {
        let style = ButtonStyle {
            background: Color::rgb(255, 255, 255),
            border_color: Color::rgb(10, 102, 216),
            ..ButtonStyle::default()
        };
        let scale = 1.5;
        let mut view = View::new(200.0, 60.0);
        view.set_dpi(144);
        view.button("b", "OK", style);
        let document = view.build(measure);
        let rects: Vec<(f32, f32)> = document
            .elements
            .iter()
            .filter_map(|element| match element {
                Element::Rect { x, width, .. } => Some((*x, *width)),
                _ => None,
            })
            .collect();
        let [outer, inner] = rects.as_slice() else {
            panic!("按钮应画出外框和内填充：{rects:?}");
        };
        assert!(
            ((inner.0 - outer.0) * scale - 1.0).abs() < 0.01,
            "四边 1 物理像素"
        );
        assert!(
            ((outer.1 - inner.1) * scale - 2.0).abs() < 0.01,
            "左右各 1 物理像素"
        );
    }

    #[test]
    fn a_hovered_button_swaps_fill_and_text_but_keeps_the_border() {
        let style = ButtonStyle {
            background: Color::rgb(245, 245, 247),
            border_color: Color::rgb(1, 2, 3),
            hover_border_color: Color::rgb(1, 2, 3),
            color: Color::rgb(0, 0, 0),
            hover_background: Color::rgb(4, 5, 6),
            hover_color: Color::rgb(255, 255, 255),
            ..ButtonStyle::default()
        };
        let mut view = View::new(200.0, 60.0);
        view.pointer(10.0, 10.0);
        view.button("b", "OK", style.clone());
        let _ = view.build(measure);
        std::thread::sleep(Duration::from_millis(150));
        let mut view = View::new(200.0, 60.0);
        view.pointer(10.0, 10.0);
        view.button("b", "OK", style);
        let document = view.build(measure);
        let rects: Vec<Color> = document
            .elements
            .iter()
            .filter_map(|element| match element {
                Element::Rect { color, .. } => Some(*color),
                _ => None,
            })
            .collect();
        assert_eq!(
            rects,
            [Color::rgb(1, 2, 3), Color::rgb(4, 5, 6)],
            "悬停只换填充，边框色不变"
        );
        let text = document.elements.iter().find_map(|element| match element {
            Element::Text { color, .. } => Some(*color),
            _ => None,
        });
        assert_eq!(text, Some(Color::rgb(255, 255, 255)));
    }

    #[test]
    fn image_uses_natural_size_and_explicit_size() {
        let mut view = View::new(200.0, 100.0);
        view.set_dpi(96);
        view.image(Arc::new(Pixmap::new(4, 2).expect("pixmap")));
        let document = view.build(measure);
        let image = document
            .elements
            .iter()
            .find_map(|element| match element {
                Element::StaticImage(image) => Some(image),
                _ => None,
            })
            .expect("应产生 StaticImage");
        assert_eq!((image.width, image.height), (4.0, 2.0));

        let mut view = View::new(200.0, 100.0);
        view.set_dpi(96);
        let id = view.image(Arc::new(Pixmap::new(4, 2).expect("pixmap")));
        view.set_width(id, 20.0).set_height(id, 10.0);
        let document = view.build(measure);
        let image = document
            .elements
            .iter()
            .find_map(|element| match element {
                Element::StaticImage(image) => Some(image),
                _ => None,
            })
            .expect("应产生 StaticImage");
        assert_eq!((image.width, image.height), (20.0, 10.0));
    }

    /// 文档里某段文字的左边界；用来验证布局位移。
    fn text_x(document: &Document, text: &str) -> f32 {
        document
            .elements
            .iter()
            .find_map(|element| match element {
                Element::Text { x, text: line, .. } if line.as_str() == text => Some(*x),
                _ => None,
            })
            .unwrap_or_else(|| panic!("没有找到文字 {text:?}"))
    }

    #[test]
    fn size_setters_write_the_node_and_clamp_bad_values() {
        let mut view = View::new(400.0, 300.0);
        let a = view.label("a", LabelStyle::default());
        let b = view.label("b", LabelStyle::default());

        view.set_width(a, 140.0)
            .set_height(a, 20.0)
            .set_min_width(a, 50.0)
            .set_max_width(a, 200.0)
            .set_min_height(a, 10.0)
            .set_max_height(a, 30.0)
            .set_width_percent(b, 0.25)
            .set_height_percent(b, 0.5)
            .set_grow(b, 2.0)
            .set_shrink(b, 0.0)
            .set_align_self(b, Align::Center);

        let node_a = &view.tree.nodes[a];
        assert_eq!(node_a.width, SizeSpec::Fixed(140.0));
        assert_eq!(node_a.height, SizeSpec::Fixed(20.0));
        assert_eq!(node_a.min_width, 50.0);
        assert_eq!(node_a.max_width, 200.0);
        assert_eq!(node_a.min_height, 10.0);
        assert_eq!(node_a.max_height, 30.0);

        let node_b = &view.tree.nodes[b];
        assert_eq!(node_b.width, SizeSpec::Percent(0.25));
        assert_eq!(node_b.height, SizeSpec::Percent(0.5));
        assert_eq!(node_b.grow, 2.0);
        assert_eq!(node_b.shrink, 0.0);
        assert_eq!(node_b.align_self, Some(Align::Center));

        // 非法值按边界夹住，不把负尺寸带进布局。
        view.set_width(a, -10.0).set_width_percent(b, 2.0);
        assert_eq!(view.tree.nodes[a].width, SizeSpec::Fixed(0.0));
        assert_eq!(view.tree.nodes[b].width, SizeSpec::Percent(1.0));
    }

    #[test]
    fn fixed_width_shifts_the_next_item_in_a_row() {
        let mut view = View::new(400.0, 100.0);
        view.row(StackStyle::gap(8.0), |ui| {
            let a = ui.label("a", LabelStyle::default());
            ui.set_width(a, 100.0);
            ui.label("b", LabelStyle::default());
        });

        let document = view.build(measure);
        assert!((text_x(&document, "a") - 0.0).abs() < 0.01);
        assert!((text_x(&document, "b") - 108.0).abs() < 0.01);
    }

    #[test]
    fn percent_width_is_relative_to_the_parent_content_width() {
        let mut view = View::new(400.0, 100.0);
        let row = view.row(StackStyle::gap(0.0), |ui| {
            let a = ui.label("a", LabelStyle::default());
            ui.set_width_percent(a, 0.5);
            ui.label("b", LabelStyle::default());
        });
        // 父容器宽度要确定，百分比才有意义。
        view.set_width(row, 400.0);

        let document = view.build(measure);
        let b = text_x(&document, "b");
        assert!((b - 200.0).abs() < 0.01, "b.x={b}");
    }

    #[test]
    fn grow_takes_the_remaining_row_space() {
        let mut view = View::new(400.0, 100.0);
        let row = view.row(StackStyle::gap(8.0), |ui| {
            let a = ui.label("a", LabelStyle::default());
            ui.set_width(a, 100.0);
            let filler = ui.spacer(0.0, 0.0);
            ui.set_grow(filler, 1.0);
            ui.label("b", LabelStyle::default());
        });
        view.set_width(row, 400.0);

        let document = view.build(measure);
        let b_width = measure("b", FontSlot::Candidate, LabelStyle::default().size).0;
        assert!((text_x(&document, "b") + b_width - 400.0).abs() < 0.01);
    }

    #[test]
    fn align_self_overrides_the_column_alignment() {
        let mut view = View::new(400.0, 100.0);
        let column = view.column(StackStyle::gap(8.0), |ui| {
            let a = ui.label("abc", LabelStyle::default());
            ui.set_align_self(a, Align::Center);
        });
        view.set_width(column, 400.0);

        let document = view.build(measure);
        let width = measure("abc", FontSlot::Candidate, LabelStyle::default().size).0;
        let x = text_x(&document, "abc");
        assert!(
            (x - (400.0 - width) / 2.0).abs() < 0.01,
            "x={x} width={width}"
        );
    }

    #[test]
    fn stretch_fills_the_column_content_width() {
        let mut view = View::new(400.0, 100.0);
        let column = view.column(StackStyle::gap(0.0), |ui| {
            let panel = ui.panel(PanelStyle::default(), |_| {});
            ui.set_align_self(panel, Align::Stretch);
        });
        view.set_width(column, 400.0);

        let document = view.build(measure);
        let width = document
            .elements
            .iter()
            .find_map(|element| match element {
                Element::Rect { width, .. } => Some(*width),
                _ => None,
            })
            .expect("面板应画出一个矩形");
        assert!((width - 400.0).abs() < 0.01, "width={width}");
    }

    #[test]
    fn grid_places_cells_in_columns_with_gaps() {
        let mut view = View::new(200.0, 100.0);
        let grid = view.grid(
            GridStyle {
                columns: vec![GridTrack::Fixed(50.0), GridTrack::Fraction(1.0)],
                rows: vec![GridTrack::Auto],
                column_gap: Some(10.0),
                ..GridStyle::default()
            },
            |ui| {
                ui.label("a", LabelStyle::default());
                ui.label("b", LabelStyle::default());
            },
        );
        view.set_width(grid, 200.0);

        let document = view.build(measure);
        assert!((text_x(&document, "a") - 0.0).abs() < 0.01);
        assert!((text_x(&document, "b") - 60.0).abs() < 0.01);
    }

    #[test]
    fn grid_column_span_pushes_auto_flow_to_the_next_row() {
        let mut view = View::new(100.0, 100.0);
        let grid = view.grid(
            GridStyle {
                columns: vec![GridTrack::Fixed(50.0), GridTrack::Fixed(50.0)],
                rows: vec![GridTrack::Auto, GridTrack::Auto],
                ..GridStyle::default()
            },
            |ui| {
                let wide = ui.label("wide", LabelStyle::default());
                ui.set_column_span(wide, 2);
                ui.label("next", LabelStyle::default());
            },
        );
        view.set_width(grid, 100.0);

        let document = view.build(measure);
        let next_x = text_x(&document, "next");
        let next_y = document
            .elements
            .iter()
            .find_map(|element| match element {
                Element::Text { x, y, text, .. } if text == "next" => Some((*x, *y)),
                _ => None,
            })
            .map(|(_, y)| y)
            .unwrap();
        assert!((next_x - 0.0).abs() < 0.01, "next.x={next_x}");
        assert!(next_y > 0.0, "next.y={next_y}");
    }

    #[test]
    fn table_builds_header_separator_and_rows() {
        let mut view = View::new(200.0, 200.0);
        let table = view.table(
            TableStyle {
                columns: vec![GridTrack::Fraction(1.0), GridTrack::Fixed(60.0)],
                cell_padding: Edges::default(),
                separator_thickness: 2.0,
                ..TableStyle::default()
            },
            |table| {
                table.header(|row| {
                    row.label("h1", LabelStyle::default());
                    row.label("h2", LabelStyle::default());
                });
                table.separator();
                table.row(|row| {
                    row.label("a", LabelStyle::default());
                    row.label("b", LabelStyle::default());
                });
            },
        );
        view.set_width(table, 200.0);

        let document = view.build(measure);
        let line_height = measure("国", FontSlot::Candidate, 16.0).1;
        let h2 = document
            .elements
            .iter()
            .find_map(|element| match element {
                Element::Text { x, text, .. } if text == "h2" => Some(*x),
                _ => None,
            })
            .unwrap();
        assert!((h2 - 140.0).abs() < 0.01, "h2.x={h2}");

        let separator = document
            .elements
            .iter()
            .find_map(|element| match element {
                Element::Rect {
                    y, height, width, ..
                } if (*height - 2.0).abs() < 0.01 => Some((*y, *width)),
                _ => None,
            })
            .expect("应有分隔线");
        assert!(
            (separator.0 - line_height).abs() < 0.01,
            "separator.y={}",
            separator.0
        );
        assert!(
            (separator.1 - 200.0).abs() < 0.01,
            "separator.width={}",
            separator.1
        );

        let body_y = document
            .elements
            .iter()
            .find_map(|element| match element {
                Element::Text { y, text, .. } if text == "a" => Some(*y),
                _ => None,
            })
            .unwrap();
        assert!(
            (body_y - (line_height + 2.0)).abs() < 0.01,
            "body.y={body_y}"
        );
    }

    #[test]
    fn table_cells_can_center_content_vertically() {
        let build = |justify| {
            let mut view = View::new(200.0, 200.0);
            let table = view.table(
                TableStyle {
                    columns: vec![GridTrack::Fraction(1.0), GridTrack::Fixed(60.0)],
                    cell_padding: Edges::default(),
                    cell_justify: justify,
                    ..TableStyle::default()
                },
                |table| {
                    table.row(|row| {
                        row.label("a", LabelStyle::default());
                        row.cell(|ui| {
                            ui.spacer(0.0, 40.0);
                        });
                    });
                },
            );
            view.set_width(table, 200.0);
            let document = view.build(measure);
            document
                .elements
                .iter()
                .find_map(|element| match element {
                    Element::Text { y, text, .. } if text == "a" => Some(*y),
                    _ => None,
                })
                .unwrap()
        };
        let start = build(Justify::Start);
        let center = build(Justify::Center);
        assert!(
            center > start + 1.0,
            "居中的标签应下移：start={start} center={center}"
        );
    }

    #[test]
    fn text_block_wraps_and_grows_the_line_count() {
        let mut view = View::new(100.0, 200.0);
        view.column(StackStyle::gap(0.0), |ui| {
            let block = ui.text_block(
                "中文自动换行",
                TextBlockStyle {
                    auto_text_wrapping: true,
                    size: 14.0,
                    ..TextBlockStyle::default()
                },
            );
            ui.set_width(block, 30.0);
            ui.label("tail", LabelStyle::default());
        });

        let document = view.build(measure);
        let line_height = measure("国", FontSlot::Candidate, 14.0).1;
        let expected = 2.0 * line_height + 2.0;
        let tail = document
            .elements
            .iter()
            .find_map(|element| match element {
                Element::Text { y, text, .. } if text == "tail" => Some(*y),
                _ => None,
            })
            .expect("应有 tail 文字");
        assert!(
            (tail - expected).abs() < 0.01,
            "tail.y={tail} expected={expected}"
        );
    }

    #[test]
    fn text_block_max_lines_clamps_the_height() {
        let mut view = View::new(100.0, 200.0);
        view.column(StackStyle::gap(0.0), |ui| {
            let block = ui.text_block(
                "中文自动换行",
                TextBlockStyle {
                    auto_text_wrapping: true,
                    max_lines: 1,
                    size: 14.0,
                    ..TextBlockStyle::default()
                },
            );
            ui.set_width(block, 30.0);
            ui.label("tail", LabelStyle::default());
        });

        let document = view.build(measure);
        let line_height = measure("国", FontSlot::Candidate, 14.0).1;
        let tail = document
            .elements
            .iter()
            .find_map(|element| match element {
                Element::Text { y, text, .. } if text == "tail" => Some(*y),
                _ => None,
            })
            .expect("应有 tail 文字");
        assert!((tail - line_height).abs() < 0.01, "tail.y={tail}");
    }

    #[test]
    fn text_block_keeps_manual_lines_without_auto_wrapping() {
        let mut view = View::new(100.0, 200.0);
        view.column(StackStyle::gap(0.0), |ui| {
            let block = ui.text_block("a\nb", TextBlockStyle::default());
            ui.set_width(block, 10.0);
            ui.label("tail", LabelStyle::default());
        });

        let document = view.build(measure);
        let line_height = measure("国", FontSlot::Candidate, 14.0).1;
        let tail = document
            .elements
            .iter()
            .find_map(|element| match element {
                Element::Text { y, text, .. } if text == "tail" => Some(*y),
                _ => None,
            })
            .expect("应有 tail 文字");
        // 不自动换行时宽度不影响高度；两行文本按 measure 的整段高度算。
        let height = measure("a\nb", FontSlot::Candidate, 14.0).1;
        assert!(
            (tail - height).abs() < 0.01,
            "tail.y={tail} expected={height}"
        );
        assert!(line_height > 0.0);
    }

    #[test]
    fn radio_button_draws_fill_only_when_selected() {
        let mut view = View::new(120.0, 80.0);
        view.set_dpi(96);
        view.column(StackStyle::gap(8.0), |ui| {
            ui.radio_button(
                "off",
                RadioButtonStyle {
                    group: "g".to_owned(),
                    index: 0,
                    ..RadioButtonStyle::default()
                },
            );
            ui.radio_button(
                "on",
                RadioButtonStyle {
                    group: "g".to_owned(),
                    index: 1,
                    value: true,
                    ..RadioButtonStyle::default()
                },
            );
        });
        let document = view.build(measure);
        let circles = document
            .elements
            .iter()
            .filter(|element| matches!(element, Element::Circle { .. }))
            .count();
        assert_eq!(circles, 5, "未选中 2 个圆，选中再加 1 个填充圆");
        let radii: Vec<f32> = document
            .elements
            .iter()
            .filter_map(|element| match element {
                Element::Circle { radius, .. } => Some(*radius),
                _ => None,
            })
            .collect();
        assert!(radii.contains(&9.0), "外圆半径 18 / 2 = 9：{radii:?}");
        assert!(radii.contains(&8.0), "内圆半径 9 - 1 = 8：{radii:?}");
        assert!(
            radii.contains(&6.0),
            "填充圆直径 18 - 6 = 12，半径 6：{radii:?}"
        );
        assert_eq!(document.regions.len(), 2);
        assert_eq!(document.regions[0].name, "off");
        assert!(
            document.regions[0]
                .handlers
                .iter()
                .any(|(event, value)| event == "radio_value" && value == "false")
        );
        assert!(
            document.regions[1]
                .handlers
                .iter()
                .any(|(event, value)| event == "radio_value" && value == "true")
        );
    }

    #[test]
    fn radio_button_keeps_physical_border_and_gap_at_higher_dpi() {
        let mut view = View::new(120.0, 80.0);
        view.set_dpi(144);
        view.radio_button(
            "on",
            RadioButtonStyle {
                group: "g".to_owned(),
                value: true,
                ..RadioButtonStyle::default()
            },
        );
        let document = view.build(measure);
        let radii: Vec<f32> = document
            .elements
            .iter()
            .filter_map(|element| match element {
                Element::Circle { radius, .. } => Some(*radius),
                _ => None,
            })
            .collect();
        // 150%：18 px 直径 = 12 点，外圆半径 6 点；边框 1 px = 2/3 点；
        // 填充圆直径 12 px = 8 点，半径 4 点。
        assert!(radii.contains(&6.0), "外圆半径 6 点：{radii:?}");
        assert!(
            radii
                .iter()
                .any(|radius| (*radius - 16.0 / 3.0).abs() < 0.01),
            "内圆 6 - 2/3 = 5.333 点：{radii:?}"
        );
        assert!(radii.contains(&4.0), "填充圆半径 4 点：{radii:?}");
    }

    #[test]
    fn radio_button_animates_the_fill_between_false_and_true() {
        let mut view = View::new(80.0, 80.0);
        view.set_dpi(96);
        view.radio_button("anim", RadioButtonStyle::default());
        let idle = view.build(measure);
        assert!(!idle.animating, "未选中不跑动画");

        let mut view = View::new(80.0, 80.0);
        view.set_dpi(96);
        view.radio_button(
            "anim",
            RadioButtonStyle {
                value: true,
                ..RadioButtonStyle::default()
            },
        );
        let start = view.build(measure);
        assert!(start.animating, "false → true 已开始，80ms 内还要重绘");

        std::thread::sleep(Duration::from_millis(120));
        let mut view = View::new(80.0, 80.0);
        view.set_dpi(96);
        view.radio_button(
            "anim",
            RadioButtonStyle {
                value: true,
                ..RadioButtonStyle::default()
            },
        );
        let done = view.build(measure);
        assert!(!done.animating, "80ms 后动画结束");
        let radii: Vec<f32> = done
            .elements
            .iter()
            .filter_map(|element| match element {
                Element::Circle { radius, .. } => Some(*radius),
                _ => None,
            })
            .collect();
        assert!(radii.contains(&6.0), "填充圆最终半径 6：{radii:?}");

        // true → false：又开始一段收缩，完成后填充圆消失。
        let mut view = View::new(80.0, 80.0);
        view.set_dpi(96);
        view.radio_button("anim", RadioButtonStyle::default());
        let shrinking = view.build(measure);
        assert!(shrinking.animating, "true → false 已开始");
        std::thread::sleep(Duration::from_millis(120));
        let mut view = View::new(80.0, 80.0);
        view.set_dpi(96);
        view.radio_button("anim", RadioButtonStyle::default());
        let empty = view.build(measure);
        assert!(!empty.animating, "收缩也应在 80ms 内结束");
        assert_eq!(
            empty
                .elements
                .iter()
                .filter(|element| matches!(element, Element::Circle { .. }))
                .count(),
            2,
            "收缩完成只剩边框两层"
        );
    }

    #[test]
    fn radio_groups_keep_their_own_animation_and_handlers() {
        let mut view = View::new(160.0, 80.0);
        view.set_dpi(96);
        view.radio_button(
            "g1-a",
            RadioButtonStyle {
                group: "g1".to_owned(),
                ..RadioButtonStyle::default()
            },
        );
        view.radio_button(
            "g2-a",
            RadioButtonStyle {
                group: "g2".to_owned(),
                value: true,
                ..RadioButtonStyle::default()
            },
        );
        let document = view.build(measure);
        assert!(!document.animating, "首次显示不播动画");
        let groups: Vec<&str> = document
            .regions
            .iter()
            .filter_map(|region| {
                region
                    .handlers
                    .iter()
                    .find(|(event, _)| event == "radio_changed")
                    .map(|(_, group)| group.as_str())
            })
            .collect();
        assert_eq!(groups, ["g1", "g2"]);
        assert_eq!(
            document
                .elements
                .iter()
                .filter(|element| matches!(element, Element::Circle { .. }))
                .count(),
            5,
            "g1 未选中 2 个圆，g2 选中 3 个圆"
        );
    }

    #[test]
    fn radio_group_get_value_returns_the_selected_index_or_minus_one() {
        let mut view = View::new(160.0, 80.0);
        view.set_dpi(96);
        view.radio_button(
            "g-a",
            RadioButtonStyle {
                group: "g".to_owned(),
                index: 10,
                ..RadioButtonStyle::default()
            },
        );
        view.radio_button(
            "g-b",
            RadioButtonStyle {
                group: "g".to_owned(),
                index: 20,
                value: true,
                ..RadioButtonStyle::default()
            },
        );
        assert_eq!(view.radio_group_get_value("g"), 20);
        assert_eq!(view.radio_group_get_value("没有这一组"), -1);

        let mut view = View::new(80.0, 80.0);
        view.set_dpi(96);
        view.radio_button(
            "empty",
            RadioButtonStyle {
                group: "empty".to_owned(),
                index: 1,
                ..RadioButtonStyle::default()
            },
        );
        assert_eq!(view.radio_group_get_value("empty"), -1);
    }

    #[test]
    fn radio_group_set_value_selects_and_starts_animation() {
        let mut view = View::new(120.0, 80.0);
        view.set_dpi(96);
        view.radio_button(
            "set-a",
            RadioButtonStyle {
                group: "set".to_owned(),
                index: 0,
                ..RadioButtonStyle::default()
            },
        );
        view.radio_button(
            "set-b",
            RadioButtonStyle {
                group: "set".to_owned(),
                index: 1,
                ..RadioButtonStyle::default()
            },
        );
        assert_eq!(view.radio_group_get_value("set"), -1);
        assert!(view.radio_group_set_value("set", 1));
        assert_eq!(view.radio_group_get_value("set"), 1);
        let document = view.build(measure);
        assert!(document.animating, "false → true 启动动画");

        let mut view = View::new(120.0, 80.0);
        view.set_dpi(96);
        view.radio_button(
            "set2-a",
            RadioButtonStyle {
                group: "set2".to_owned(),
                index: 0,
                value: true,
                ..RadioButtonStyle::default()
            },
        );
        view.radio_button(
            "set2-b",
            RadioButtonStyle {
                group: "set2".to_owned(),
                index: 1,
                ..RadioButtonStyle::default()
            },
        );
        assert!(view.radio_group_set_value("set2", 0));
        let document = view.build(measure);
        assert!(!document.animating, "已经是 true，不重复动画");
        assert!(!view.radio_group_set_value("没有这一组", 0));
    }

    #[test]
    #[should_panic(expected = "index `7` 重复")]
    fn radio_group_rejects_duplicate_index() {
        let mut view = View::new(80.0, 80.0);
        view.radio_button(
            "a",
            RadioButtonStyle {
                group: "g".to_owned(),
                index: 7,
                ..RadioButtonStyle::default()
            },
        );
        view.radio_button(
            "b",
            RadioButtonStyle {
                group: "g".to_owned(),
                index: 7,
                ..RadioButtonStyle::default()
            },
        );
    }

    #[test]
    fn check_box_draws_fill_and_mark_only_when_selected() {
        let mut view = View::new(80.0, 60.0);
        view.set_dpi(96);
        view.column(StackStyle::gap(8.0), |ui| {
            ui.check_box("off", CheckBoxStyle::default());
            ui.check_box(
                "on",
                CheckBoxStyle {
                    value: true,
                    ..CheckBoxStyle::default()
                },
            );
        });
        let document = view.build(measure);
        let paths: Vec<Color> = document
            .elements
            .iter()
            .filter_map(|element| match element {
                Element::Path { color, .. } => Some(*color),
                _ => None,
            })
            .collect();
        assert_eq!(
            paths.len(),
            4,
            "未选中：外框 + 内圈；选中：外框 + 对勾（填充和外框同色，合并成一次）"
        );
        assert_eq!(
            paths
                .iter()
                .filter(|color| **color == Color::rgb(48, 108, 220))
                .count(),
            2,
            "两个外框"
        );
        assert_eq!(
            paths
                .iter()
                .filter(|color| **color == Color::rgb(32, 32, 40))
                .count(),
            1,
            "未选中的内圈"
        );
        assert_eq!(
            paths
                .iter()
                .filter(|color| **color == Color::rgb(255, 255, 255))
                .count(),
            1,
            "选中的对勾"
        );
        assert_eq!(document.regions.len(), 2);
        assert_eq!(
            document.regions[0].handlers,
            [("check_box_value".to_owned(), "false".to_owned())]
        );
        assert_eq!(
            document.regions[1].handlers,
            [("check_box_value".to_owned(), "true".to_owned())]
        );
    }

    #[test]
    fn check_box_uses_fore_back_and_line_colors() {
        let mut view = View::new(80.0, 60.0);
        view.set_dpi(96);
        let style = CheckBoxStyle {
            fore_color: Color::rgb(1, 2, 3),
            back_color: Color::rgb(4, 5, 6),
            line_color: Color::rgb(7, 8, 9),
            ..CheckBoxStyle::default()
        };
        view.column(StackStyle::gap(8.0), |ui| {
            ui.check_box("off", style.clone());
            ui.check_box(
                "on",
                CheckBoxStyle {
                    value: true,
                    ..style
                },
            );
        });
        let document = view.build(measure);
        let colors: Vec<Color> = document
            .elements
            .iter()
            .filter_map(|element| match element {
                Element::Path { color, .. } => Some(*color),
                _ => None,
            })
            .collect();
        assert_eq!(
            colors
                .iter()
                .filter(|color| **color == Color::rgb(1, 2, 3))
                .count(),
            2,
            "fore_color 只管两个外框"
        );
        assert_eq!(
            colors
                .iter()
                .filter(|color| **color == Color::rgb(4, 5, 6))
                .count(),
            1,
            "back_color 只管未选中的内部空白"
        );
        assert_eq!(
            colors
                .iter()
                .filter(|color| **color == Color::rgb(7, 8, 9))
                .count(),
            1,
            "line_color 只管两条直线"
        );
    }

    #[test]
    fn check_box_animates_the_fill_between_false_and_true() {
        let mut view = View::new(80.0, 60.0);
        view.set_dpi(96);
        view.check_box("check-anim", CheckBoxStyle::default());
        let idle = view.build(measure);
        assert!(!idle.animating, "未选中不跑动画");

        let mut view = View::new(80.0, 60.0);
        view.set_dpi(96);
        view.check_box(
            "check-anim",
            CheckBoxStyle {
                value: true,
                ..CheckBoxStyle::default()
            },
        );
        let start = view.build(measure);
        assert!(start.animating, "false → true 已开始，80ms 内还要重绘");
        assert!(
            !start.elements.iter().any(|element| matches!(
                element,
                Element::Path {
                    color,
                    ..
                } if *color == Color::rgb(255, 255, 255)
            )),
            "动画刚开始时对勾还没出现"
        );

        std::thread::sleep(Duration::from_millis(120));
        let mut view = View::new(80.0, 60.0);
        view.set_dpi(96);
        view.check_box(
            "check-anim",
            CheckBoxStyle {
                value: true,
                ..CheckBoxStyle::default()
            },
        );
        let done = view.build(measure);
        assert!(!done.animating, "80ms 后动画结束");
        assert!(
            done.elements.iter().any(|element| matches!(
                element,
                Element::Path {
                    color,
                    ..
                } if *color == Color::rgb(255, 255, 255)
            )),
            "动画结束后对勾完全显示"
        );

        // true → false：又开始一段收缩，完成后只剩外框和内圈。
        let mut view = View::new(80.0, 60.0);
        view.set_dpi(96);
        view.check_box("check-anim", CheckBoxStyle::default());
        let shrinking = view.build(measure);
        assert!(shrinking.animating, "true → false 已开始");
        std::thread::sleep(Duration::from_millis(120));
        let mut view = View::new(80.0, 60.0);
        view.set_dpi(96);
        view.check_box("check-anim", CheckBoxStyle::default());
        let empty = view.build(measure);
        assert!(!empty.animating, "收缩也应在 80ms 内结束");
        assert_eq!(
            empty
                .elements
                .iter()
                .filter(|element| matches!(element, Element::Path { .. }))
                .count(),
            2,
            "收缩完成只剩外框和内圈"
        );
    }

    #[test]
    fn check_box_mark_uses_the_requested_segment_lengths() {
        let points = check_mark_points(0.0, 0.0, 18.0);
        let length =
            |a: (f32, f32), b: (f32, f32)| ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
        let short = length(points[0], points[1]);
        let long = length(points[1], points[2]);
        assert!((short - 4.95).abs() < 0.01, "短段 18px 时应约 4.95px");
        assert!((long - 7.65).abs() < 0.01, "长段 18px 时应约 7.65px");
        assert!((long - short - 2.7).abs() < 0.01, "两段长度差约 2.7px");
        let first = (points[1].0 - points[0].0, points[1].1 - points[0].1);
        let second = (points[2].0 - points[1].0, points[2].1 - points[1].1);
        assert!(
            (first.0 * second.0 + first.1 * second.1).abs() < 0.01,
            "两段仍然互相垂直"
        );
    }

    #[test]
    fn switch_draws_track_and_thumb_on_the_correct_side() {
        let mut view = View::new(120.0, 80.0);
        view.set_dpi(96);
        let style = SwitchStyle {
            border_color: Color::rgb(1, 2, 3),
            back_color: Color::rgb(4, 5, 6),
            fill_color: Color::rgb(10, 11, 12),
            on_slider_color: Color::rgb(13, 14, 15),
            off_slider_color: Color::rgb(16, 17, 18),
            ..SwitchStyle::default()
        };
        view.column(StackStyle::gap(8.0), |ui| {
            ui.switch("off", style.clone());
            ui.switch(
                "on",
                SwitchStyle {
                    value: true,
                    ..style
                },
            );
        });
        let document = view.build(measure);

        let rects: Vec<(f32, f32, f32, f32, f32, Color)> = document
            .elements
            .iter()
            .filter_map(|element| match element {
                Element::Rect {
                    x,
                    y,
                    width,
                    height,
                    radius,
                    color,
                } => Some((*x, *y, *width, *height, *radius, *color)),
                _ => None,
            })
            .collect();
        assert_eq!(rects.len(), 4, "关闭：外框 + 背景；打开：外框 + 填充");
        let (x, y, width, height, radius, color) = rects[0];
        assert!((x - 0.0).abs() < 0.01 && (y - 0.0).abs() < 0.01);
        assert!((width - 38.0).abs() < 0.01 && (height - 18.0).abs() < 0.01);
        assert!((radius - 9.0).abs() < 0.01);
        assert_eq!(color, Color::rgb(1, 2, 3));
        let (x, y, width, height, radius, color) = rects[1];
        assert!((x - 1.0).abs() < 0.01 && (y - 1.0).abs() < 0.01);
        assert!((width - 36.0).abs() < 0.01 && (height - 16.0).abs() < 0.01);
        assert!((radius - 8.0).abs() < 0.01);
        assert_eq!(color, Color::rgb(4, 5, 6));
        assert!((rects[2].1 - 26.0).abs() < 0.01);
        assert_eq!(rects[2].5, Color::rgb(1, 2, 3));
        let (x, y, width, height, radius, color) = rects[3];
        assert!((x - 1.0).abs() < 0.01 && (y - 27.0).abs() < 0.01);
        assert!((width - 36.0).abs() < 0.01 && (height - 16.0).abs() < 0.01);
        assert!((radius - 8.0).abs() < 0.01);
        assert_eq!(color, Color::rgb(10, 11, 12));

        let circles: Vec<(f32, f32, f32, Color)> = document
            .elements
            .iter()
            .filter_map(|element| match element {
                Element::Circle {
                    cx,
                    cy,
                    radius,
                    color,
                } => Some((*cx, *cy, *radius, *color)),
                _ => None,
            })
            .collect();
        assert_eq!(circles.len(), 2);
        let (cx, cy, radius, color) = circles[0];
        assert!((cx - 9.0).abs() < 0.01, "关闭时滑块在左：{cx}");
        assert!((cy - 9.0).abs() < 0.01 && (radius - 6.0).abs() < 0.01);
        assert_eq!(color, Color::rgb(16, 17, 18));
        let (cx, cy, _, color) = circles[1];
        assert!((cx - 29.0).abs() < 0.01, "打开时滑块在右：{cx}");
        assert!((cy - 35.0).abs() < 0.01);
        assert_eq!(color, Color::rgb(13, 14, 15));

        assert_eq!(document.regions.len(), 2);
        let HitShape::RoundRect {
            width,
            height,
            radius,
            ..
        } = &document.regions[0].shape
        else {
            panic!("开关命中区应是胶囊");
        };
        assert!((*width - 38.0).abs() < 0.01);
        assert!((*height - 18.0).abs() < 0.01);
        assert!((*radius - 9.0).abs() < 0.01);
        assert_eq!(
            document.regions[0].handlers,
            [("switch_value".to_owned(), "false".to_owned())]
        );
        assert_eq!(
            document.regions[1].handlers,
            [("switch_value".to_owned(), "true".to_owned())]
        );
    }

    #[test]
    fn switch_colors_follow_border_and_back_by_default() {
        let style = SwitchStyle::new(Color::rgb(1, 2, 3), Color::rgb(4, 5, 6));
        assert_eq!(style.fill_color, Color::rgb(1, 2, 3));
        assert_eq!(style.on_slider_color, Color::rgb(4, 5, 6));
        assert_eq!(style.off_slider_color, Color::rgb(1, 2, 3));
    }

    #[test]
    fn switch_sync_colors_reapplies_the_default_relationships() {
        let mut style = SwitchStyle {
            border_color: Color::rgb(1, 2, 3),
            back_color: Color::rgb(4, 5, 6),
            fill_color: Color::rgb(7, 8, 9),
            on_slider_color: Color::rgb(10, 11, 12),
            off_slider_color: Color::rgb(13, 14, 15),
            ..SwitchStyle::default()
        };
        style.sync_colors();
        assert_eq!(style.fill_color, Color::rgb(1, 2, 3));
        assert_eq!(style.on_slider_color, Color::rgb(4, 5, 6));
        assert_eq!(style.off_slider_color, Color::rgb(1, 2, 3));
    }

    #[test]
    fn switch_animates_fill_and_thumb_with_damping() {
        let style = SwitchStyle {
            border_color: Color::rgb(1, 2, 3),
            back_color: Color::rgb(4, 5, 6),
            fill_color: Color::rgb(10, 11, 12),
            on_slider_color: Color::rgb(13, 14, 15),
            off_slider_color: Color::rgb(16, 17, 18),
            ..SwitchStyle::default()
        };
        let circle = |document: &Document| -> (f32, f32, Color) {
            document
                .elements
                .iter()
                .find_map(|element| match element {
                    Element::Circle { cx, cy, color, .. } => Some((*cx, *cy, *color)),
                    _ => None,
                })
                .expect("应有圆形滑块")
        };
        let rect_colors = |document: &Document| -> Vec<Color> {
            document
                .elements
                .iter()
                .filter_map(|element| match element {
                    Element::Rect { color, .. } => Some(*color),
                    _ => None,
                })
                .collect()
        };

        let mut view = View::new(120.0, 80.0);
        view.set_dpi(96);
        view.switch("sw-anim", style.clone());
        let idle = view.build(measure);
        assert!(!idle.animating, "关闭状态不跑动画");

        let mut view = View::new(120.0, 80.0);
        view.set_dpi(96);
        view.switch(
            "sw-anim",
            SwitchStyle {
                value: true,
                ..style.clone()
            },
        );
        let start = view.build(measure);
        assert!(start.animating, "false → true 已开始");
        let (cx, _, color) = circle(&start);
        assert!((cx - 9.0).abs() < 0.01, "第一帧滑块还在左边：{cx}");
        assert_eq!(color, Color::rgb(16, 17, 18));
        assert_eq!(
            rect_colors(&start),
            [Color::rgb(1, 2, 3), Color::rgb(4, 5, 6)],
            "第一帧填充还不透明度为 0"
        );

        std::thread::sleep(Duration::from_millis(320));
        let mut view = View::new(120.0, 80.0);
        view.set_dpi(96);
        view.switch(
            "sw-anim",
            SwitchStyle {
                value: true,
                ..style.clone()
            },
        );
        let done = view.build(measure);
        assert!(!done.animating, "240ms 后动画结束");
        let (cx, _, color) = circle(&done);
        assert!((cx - 29.0).abs() < 0.01, "结束时滑块在右边：{cx}");
        assert_eq!(color, Color::rgb(13, 14, 15));
        assert_eq!(
            rect_colors(&done),
            [Color::rgb(1, 2, 3), Color::rgb(10, 11, 12)],
            "结束时填充完全不透明"
        );

        // true → false：反向动画从完整填充开始，结束后回到背景和左侧滑块。
        let mut view = View::new(120.0, 80.0);
        view.set_dpi(96);
        view.switch("sw-anim", style.clone());
        let shrinking = view.build(measure);
        assert!(shrinking.animating, "true → false 已开始");
        let (cx, _, color) = circle(&shrinking);
        assert!((cx - 29.0).abs() < 0.01);
        assert_eq!(color, Color::rgb(13, 14, 15));
        assert_eq!(
            rect_colors(&shrinking),
            [Color::rgb(1, 2, 3), Color::rgb(10, 11, 12)],
            "第一帧仍是完整填充"
        );

        std::thread::sleep(Duration::from_millis(320));
        let mut view = View::new(120.0, 80.0);
        view.set_dpi(96);
        view.switch("sw-anim", style);
        let empty = view.build(measure);
        assert!(!empty.animating, "收缩也应在 240ms 内结束");
        let (cx, _, color) = circle(&empty);
        assert!((cx - 9.0).abs() < 0.01);
        assert_eq!(color, Color::rgb(16, 17, 18));
        assert_eq!(
            rect_colors(&empty),
            [Color::rgb(1, 2, 3), Color::rgb(4, 5, 6)]
        );
    }

    #[test]
    fn ease_out_starts_fast_and_ends_slow() {
        assert!((ease_out(0.0)).abs() < 0.001);
        assert!((ease_out(1.0) - 1.0).abs() < 0.001);
        assert!((ease_out(0.5) - 0.875).abs() < 0.001);
        assert!(ease_out(0.25) > 0.25);
        let step = 1e-3;
        let start_speed = (ease_out(step) - ease_out(0.0)) / step;
        let end_speed = (ease_out(1.0) - ease_out(1.0 - step)) / step;
        assert!(start_speed > end_speed);
        assert!(end_speed < 0.01);
    }

    #[test]
    fn disabled_controls_draw_gray_and_carry_a_disabled_handler() {
        let mut view = View::new(200.0, 90.0);
        view.set_dpi(96);
        view.column(StackStyle::gap(8.0), |ui| {
            let mut radio = RadioButtonStyle {
                value: true,
                enabled: false,
                fore_color: Color::rgb(200, 10, 10),
                back_color: Color::rgb(10, 200, 10),
                ..RadioButtonStyle::default()
            };
            radio.group = "disabled-g".to_owned();
            radio.index = 0;
            ui.radio_button("disabled-radio", radio);
            ui.check_box(
                "disabled-check",
                CheckBoxStyle {
                    value: true,
                    enabled: false,
                    fore_color: Color::rgb(200, 10, 10),
                    back_color: Color::rgb(10, 200, 10),
                    line_color: Color::rgb(10, 10, 200),
                    ..CheckBoxStyle::default()
                },
            );
            ui.switch(
                "disabled-switch",
                SwitchStyle {
                    value: true,
                    enabled: false,
                    border_color: Color::rgb(200, 10, 10),
                    back_color: Color::rgb(10, 200, 10),
                    fill_color: Color::rgb(10, 200, 10),
                    on_slider_color: Color::rgb(200, 10, 10),
                    off_slider_color: Color::rgb(10, 10, 200),
                    ..SwitchStyle::default()
                },
            );
            ui.numeric_slide_rail(
                "disabled-slide",
                NumericSlideRailStyle {
                    value: 60,
                    minimum: 0,
                    maximum: 100,
                    enabled: false,
                    width: 120.0,
                    sliding_slot_color: Color::rgb(200, 10, 10),
                    slider_color: Color::rgb(10, 200, 10),
                },
            );
        });
        let document = view.build(measure);
        let colors: Vec<Color> = document
            .elements
            .iter()
            .filter_map(|element| match element {
                Element::Circle { color, .. }
                | Element::Rect { color, .. }
                | Element::Path { color, .. } => Some(*color),
                _ => None,
            })
            .collect();
        assert!(!colors.is_empty());
        let mut opaque = 0;
        for color in colors {
            assert_eq!(color.r, color.g, "禁用态应无彩色分量：{color:?}");
            assert_eq!(color.g, color.b, "禁用态应无彩色分量：{color:?}");
            if color.a == 255 {
                opaque += 1;
            } else {
                assert!(color.a < 255, "禁用态应降低不透明度：{color:?}");
            }
        }
        assert_eq!(opaque, 1, "只有数值滑轨的圆形滑块保留不透明度");
        let rail_thumb = document
            .elements
            .iter()
            .rev()
            .find_map(|element| match element {
                Element::Circle { color, .. } => Some(*color),
                _ => None,
            })
            .expect("应有数值滑轨滑块");
        assert_eq!(rail_thumb, DISABLED_SLIDE_RAIL_THUMB);
        assert_eq!(rail_thumb.a, 255);
        assert_eq!(document.regions.len(), 4);
        for region in &document.regions {
            assert!(
                region.handlers.iter().any(|(event, _)| event == "disabled"),
                "禁用区域应带 disabled 处理器：{}",
                region.name
            );
        }
    }

    #[test]
    fn mix_color_interpolates_each_component() {
        let from = Color::rgba(0, 10, 200, 100);
        let to = Color::rgba(100, 20, 50, 200);
        assert_eq!(mix_color(from, to, 0.0), from);
        assert_eq!(mix_color(from, to, 1.0), to);
        assert_eq!(mix_color(from, to, 0.5), Color::rgba(50, 15, 125, 150));
    }

    #[test]
    fn switch_keeps_physical_size_and_border_at_higher_dpi() {
        let mut view = View::new(120.0, 80.0);
        view.set_dpi(144);
        view.switch("sw", SwitchStyle::default());
        let document = view.build(measure);
        let rects: Vec<(f32, f32, f32, f32, f32)> = document
            .elements
            .iter()
            .filter_map(|element| match element {
                Element::Rect {
                    width,
                    height,
                    radius,
                    x,
                    y,
                    ..
                } => Some((*x, *y, *width, *height, *radius)),
                _ => None,
            })
            .collect();
        let (x, y, width, height, radius) = rects[0];
        assert!((x - 0.0).abs() < 0.01 && (y - 0.0).abs() < 0.01);
        assert!((width - 38.0 / 1.5).abs() < 0.01, "38 物理像素 = 25.33 点");
        assert!((height - 12.0).abs() < 0.01, "18 物理像素 = 12 点");
        assert!((radius - 6.0).abs() < 0.01);
        let (_, _, inner_width, _, inner_radius) = rects[1];
        assert!((inner_width - (38.0 / 1.5 - 2.0 / 1.5)).abs() < 0.01);
        assert!((inner_radius - 8.0 / 1.5).abs() < 0.01);

        let thumb_radius = document
            .elements
            .iter()
            .find_map(|element| match element {
                Element::Circle { radius, .. } => Some(*radius),
                _ => None,
            })
            .expect("应有圆形滑块");
        assert!(
            (thumb_radius - 4.0).abs() < 0.01,
            "18 物理像素高、直径差 6px：12px 直径 = 8 点，半径 4 点"
        );

        let HitShape::RoundRect { width, height, .. } = &document.regions[0].shape else {
            panic!("开关命中区应是胶囊");
        };
        assert!((*width - 38.0 / 1.5).abs() < 0.01);
        assert!((*height - 12.0).abs() < 0.01);
    }

    #[test]
    fn numeric_slide_rail_draws_track_and_moves_thumb() {
        let mut view = View::new(200.0, 80.0);
        view.set_dpi(96);
        view.column(StackStyle::gap(8.0), |ui| {
            for (index, value) in [0, 50, 100].iter().enumerate() {
                ui.numeric_slide_rail(
                    format!("rail-{index}"),
                    NumericSlideRailStyle {
                        value: *value,
                        minimum: 0,
                        maximum: 100,
                        enabled: true,
                        width: 120.0,
                        sliding_slot_color: Color::rgb(1, 2, 3),
                        slider_color: Color::rgb(4, 5, 6),
                    },
                );
            }
        });
        let document = view.build(measure);

        let rects: Vec<(f32, f32, f32, f32, f32, Color)> = document
            .elements
            .iter()
            .filter_map(|element| match element {
                Element::Rect {
                    x,
                    y,
                    width,
                    height,
                    radius,
                    color,
                } => Some((*x, *y, *width, *height, *radius, *color)),
                _ => None,
            })
            .collect();
        assert_eq!(rects.len(), 3);
        assert_eq!(rects[0], (0.0, 6.0, 120.0, 6.0, 3.0, Color::rgb(1, 2, 3)));

        let circles: Vec<(f32, f32, f32, Color)> = document
            .elements
            .iter()
            .filter_map(|element| match element {
                Element::Circle {
                    cx,
                    cy,
                    radius,
                    color,
                } => Some((*cx, *cy, *radius, *color)),
                _ => None,
            })
            .collect();
        assert_eq!(circles.len(), 3);
        let xs: Vec<f32> = circles.iter().map(|circle| circle.0).collect();
        assert_eq!(xs, [9.0, 60.0, 111.0]);
        let ys: Vec<f32> = circles.iter().map(|circle| circle.1).collect();
        assert_eq!(ys, [9.0, 35.0, 61.0]);
        assert!(circles.iter().all(|circle| (circle.2 - 9.0).abs() < 0.01));
        assert!(circles.iter().all(|circle| circle.3 == Color::rgb(4, 5, 6)));

        assert_eq!(document.regions.len(), 3, "只有滑块写命中区域");
        let HitShape::Circle { cx, cy, radius } = &document.regions[0].shape else {
            panic!("滑轨命中区应是圆形滑块");
        };
        assert!((*cx - 9.0).abs() < 0.01);
        assert!((*cy - 9.0).abs() < 0.01);
        assert!((*radius - 9.0).abs() < 0.01);
        let track = document.regions[0]
            .handlers
            .iter()
            .find(|(event, _)| event == "slide_rail_track")
            .expect("应带 slide_rail_track")
            .1
            .clone();
        let parts: Vec<f32> = track
            .split(',')
            .map(|part| part.parse::<f32>().expect("轨道范围应是数字"))
            .collect();
        assert_eq!(parts, [9.0, 111.0, 9.0, 0.0, 100.0]);
    }

    #[test]
    fn numeric_slide_rail_maps_and_clamps_integer_range() {
        let mut view = View::new(200.0, 60.0);
        view.set_dpi(96);
        view.column(StackStyle::gap(8.0), |ui| {
            for (index, value) in [(-50), 0, 75, 500].iter().enumerate() {
                ui.numeric_slide_rail(
                    format!("range-{index}"),
                    NumericSlideRailStyle {
                        value: *value,
                        minimum: -50,
                        maximum: 150,
                        width: 120.0,
                        ..NumericSlideRailStyle::default()
                    },
                );
            }
        });
        let document = view.build(measure);
        let xs: Vec<f32> = document
            .elements
            .iter()
            .filter_map(|element| match element {
                Element::Circle { cx, .. } => Some(*cx),
                _ => None,
            })
            .collect();
        // 中心范围 9..=111，跨度 102；-50 / 0 / 75 / 超出上限。
        assert_eq!(xs, [9.0, 34.5, 72.75, 111.0]);
    }

    #[test]
    fn numeric_slide_rail_keeps_physical_sizes_at_higher_dpi() {
        let mut view = View::new(200.0, 60.0);
        view.set_dpi(144);
        view.numeric_slide_rail("rail", NumericSlideRailStyle::default());
        let document = view.build(measure);
        let rects: Vec<(f32, f32, f32, f32, f32)> = document
            .elements
            .iter()
            .filter_map(|element| match element {
                Element::Rect {
                    x,
                    y,
                    width,
                    height,
                    radius,
                    ..
                } => Some((*x, *y, *width, *height, *radius)),
                _ => None,
            })
            .collect();
        assert_eq!(rects[0], (0.0, 4.0, 80.0, 4.0, 2.0));
        let circles: Vec<(f32, f32, f32)> = document
            .elements
            .iter()
            .filter_map(|element| match element {
                Element::Circle { cx, cy, radius, .. } => Some((*cx, *cy, *radius)),
                _ => None,
            })
            .collect();
        assert_eq!(circles[0], (6.0, 6.0, 6.0));
        let HitShape::Circle { radius, .. } = &document.regions[0].shape else {
            panic!("滑轨命中区应是圆形滑块");
        };
        assert!((*radius - 6.0).abs() < 0.01);
    }

    #[test]
    fn drop_down_button_draws_label_or_edit_and_chevron() {
        let mut view = View::new(320.0, 100.0);
        view.set_dpi(96);
        view.column(StackStyle::gap(10.0), |ui| {
            let mut style = DropDownButtonStyle {
                text: "标签".to_owned(),
                editable: false,
                expanded: false,
                width: 220.0,
                height: 32.0,
                ..DropDownButtonStyle::default()
            };
            ui.drop_down_button("dropdown-label", style.clone());
            style.text = "编辑".to_owned();
            style.editable = true;
            style.expanded = true;
            ui.drop_down_button("dropdown-edit", style);
        });
        let document = view.build(measure);

        let rects: Vec<&Element> = document
            .elements
            .iter()
            .filter(|element| matches!(element, Element::Rect { .. }))
            .collect();
        assert_eq!(rects.len(), 2, "两个圆角矩形底色");
        let labels: Vec<&str> = document
            .elements
            .iter()
            .filter_map(|element| match element {
                Element::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(labels, ["标签", "编辑"]);

        let lines: Vec<LineGeometry> = document
            .elements
            .iter()
            .filter_map(|element| match element {
                Element::Line {
                    from,
                    to,
                    thickness,
                    ..
                } => Some((*from, *to, *thickness)),
                _ => None,
            })
            .collect();
        assert_eq!(lines.len(), 4, "两个按钮各两条直线");
        for pair in lines.chunks(2) {
            let (from1, to1, thickness1) = pair[0];
            let (from2, to2, thickness2) = pair[1];
            assert_eq!(from1, from2, "两条直线端点相接");
            let length = |from: (f32, f32), to: (f32, f32)| {
                ((to.0 - from.0).powi(2) + (to.1 - from.1).powi(2)).sqrt()
            };
            let length1 = length(from1, to1);
            let length2 = length(from2, to2);
            assert!((length1 - length2).abs() < 0.01, "两条直线等长");
            assert!((thickness1 - 1.0).abs() < 0.01);
            assert!((thickness2 - 1.0).abs() < 0.01);
            let dot = (to1.0 - from1.0) * (to2.0 - from2.0) + (to1.1 - from1.1) * (to2.1 - from2.1);
            assert!(dot.abs() < 0.01, "两条直线互相垂直");
        }
        let first = lines[0];
        let second = lines[2];
        assert!((first.0).1 > (first.1).1, "expanded=false 时箭头朝下");
        assert!((second.0).1 < (second.1).1, "expanded=true 时箭头朝上");

        assert_eq!(document.regions.len(), 2);
        assert!(document.regions[0].pruned.is_empty(), "标签模式不裁剪");
        assert!(
            document.regions[1].pruned.is_empty(),
            "没有编辑器状态时文字区不裁剪"
        );
        assert_eq!(
            document.regions[0].handlers,
            [("drop_down_toggle".to_owned(), "false".to_owned())]
        );
        assert_eq!(
            document.regions[1].handlers,
            [("drop_down_toggle".to_owned(), "true".to_owned())]
        );
    }

    #[test]
    fn drop_down_button_ellipsizes_a_long_label() {
        let full = "这是一个非常非常长的下拉按钮文本，用来验证截断";
        let mut view = View::new(200.0, 60.0);
        view.set_dpi(96);
        view.drop_down_button(
            "dropdown",
            DropDownButtonStyle {
                text: full.to_owned(),
                editable: false,
                width: 110.0,
                height: 32.0,
                ..DropDownButtonStyle::default()
            },
        );
        let document = view.build(measure);
        let label = document
            .elements
            .iter()
            .find_map(|element| match element {
                Element::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .expect("应有标签");
        assert!(label.ends_with('…'), "过长标签应补省略号：{label}");
        assert!(
            label.chars().count() < full.chars().count(),
            "过长标签应被截断：{label}"
        );
    }

    #[test]
    fn drop_down_button_scales_sizes_with_dpi() {
        let mut view = View::new(320.0, 100.0);
        view.set_dpi(144);
        view.drop_down_button(
            "dropdown",
            DropDownButtonStyle {
                text: "x".to_owned(),
                width: 220.0,
                height: 32.0,
                ..DropDownButtonStyle::default()
            },
        );
        let document = view.build(measure);
        let rect = document
            .elements
            .iter()
            .find_map(|element| match element {
                Element::Rect { width, height, .. } => Some((*width, *height)),
                _ => None,
            })
            .expect("应有圆角矩形");
        assert!((rect.0 - 220.0).abs() < 0.01, "逻辑宽度 220 点");
        assert!((rect.1 - 32.0).abs() < 0.01, "逻辑高度 32 点");
        assert!((rect.0 * 1.5 - 330.0).abs() < 0.01, "150% 下 330 物理像素");
        assert!((rect.1 * 1.5 - 48.0).abs() < 0.01, "150% 下 48 物理像素");
        let text_x = document
            .elements
            .iter()
            .find_map(|element| match element {
                Element::Text { x, .. } => Some(*x),
                _ => None,
            })
            .expect("应有标签");
        assert!((text_x - 28.0).abs() < 0.01, "文字左边距 12 + 半高 16 点");
        let lines: Vec<LineGeometry> = document
            .elements
            .iter()
            .filter_map(|element| match element {
                Element::Line {
                    from,
                    to,
                    thickness,
                    ..
                } => Some((*from, *to, *thickness)),
                _ => None,
            })
            .collect();
        assert_eq!(lines.len(), 2);
        let (from, to, thickness) = lines[0];
        let length = ((to.0 - from.0).powi(2) + (to.1 - from.1).powi(2)).sqrt();
        assert!((thickness * 1.5 - 1.0).abs() < 0.01, "线宽仍为 1 物理像素");
        assert!((length - 7.5).abs() < 0.01, "箭头线长 7.5 点");
        assert!(
            (length * 1.5 - 11.25).abs() < 0.01,
            "150% 下 11.25 物理像素"
        );
        let HitShape::RoundRect { width, height, .. } = &document.regions[0].shape else {
            panic!("下拉按钮命中区应是圆角矩形");
        };
        assert!((*width - 220.0).abs() < 0.01);
        assert!((*height - 32.0).abs() < 0.01);
    }

    #[test]
    fn check_box_snaps_geometry_to_device_pixels() {
        let mut elements = Vec::new();
        let mut regions = Vec::new();
        add_check_box(
            &mut elements,
            &mut regions,
            Rect::new(10.4, 20.6, 18.0, 18.0),
            (0.0, 0.0),
            None,
            "box",
            &CheckBoxStyle::default(),
            0.0,
            1.0,
        );
        let Element::Path { commands, .. } = &elements[0] else {
            panic!("第一条应是外框路径");
        };
        let (min_x, min_y) = commands.iter().fold(
            (f32::MAX, f32::MAX),
            |(min_x, min_y), command| match command {
                PathCommand::MoveTo(x, y) | PathCommand::LineTo(x, y) => {
                    (min_x.min(*x), min_y.min(*y))
                }
                _ => (min_x, min_y),
            },
        );
        assert!((min_x - 10.0).abs() < 0.01, "x 应吸附到 10：{min_x}");
        assert!((min_y - 21.0).abs() < 0.01, "y 应吸附到 21：{min_y}");

        // 嵌在面板里时按 `drawn + local` 的绝对位置吸附。
        let mut elements = Vec::new();
        add_check_box(
            &mut elements,
            &mut regions,
            Rect::new(10.4, 20.6, 18.0, 18.0),
            (5.25, 7.75),
            None,
            "nested",
            &CheckBoxStyle::default(),
            0.0,
            1.0,
        );
        let Element::Path { commands, .. } = &elements[0] else {
            panic!("第一条应是外框路径");
        };
        let min_x = commands
            .iter()
            .filter_map(|command| match command {
                PathCommand::MoveTo(x, _) | PathCommand::LineTo(x, _) => Some(*x),
                _ => None,
            })
            .fold(f32::MAX, f32::min);
        assert!(
            (5.25 + min_x - 16.0).abs() < 0.01,
            "绝对 x 应吸附到 16：{}",
            5.25 + min_x
        );
    }

    #[test]
    fn basket_snaps_edges_to_device_pixels() {
        let scale = 1.25;
        let drawn = (5.25, 7.75);
        let geometry = Rc::new(Cell::new(Rect::default()));
        let style = BasketStyle {
            border_dash: false,
            ..BasketStyle::default()
        };
        let mut elements = Vec::new();
        let mut shaper = MeasureShaper::new(measure);
        basket::add_basket(
            &mut elements,
            Rect::new(10.4, 20.6, 50.0, 30.0),
            drawn,
            &style,
            &geometry,
            scale,
            &mut shaper,
        );

        // 绝对坐标 (15.65, 28.35) / (65.65, 58.35) 在 125% 下分别吸附到物理像素 20 / 35 / 82 / 73。
        let screen = geometry.get();
        assert!((screen.x - 16.0).abs() < 0.01, "x={}", screen.x);
        assert!((screen.y - 28.0).abs() < 0.01, "y={}", screen.y);
        assert!(
            (screen.right() - 65.6).abs() < 0.01,
            "right={}",
            screen.right()
        );
        assert!(
            (screen.bottom() - 58.4).abs() < 0.01,
            "bottom={}",
            screen.bottom()
        );

        let Some(Element::Rect {
            x,
            y,
            width,
            height,
            ..
        }) = elements.first()
        else {
            panic!("第一条应是篮子底色矩形");
        };
        assert!((drawn.0 + x - screen.x).abs() < 0.01);
        assert!((drawn.1 + y - screen.y).abs() < 0.01);
        assert!((width - screen.width).abs() < 0.01);
        assert!((height - screen.height).abs() < 0.01);

        let Some(Element::Path { commands, .. }) = elements.get(1) else {
            panic!("第二条应是篮子实线边框");
        };
        let mut bounds = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for command in commands {
            if let PathCommand::MoveTo(px, py) | PathCommand::LineTo(px, py) = command {
                bounds.0 = bounds.0.min(*px);
                bounds.1 = bounds.1.min(*py);
                bounds.2 = bounds.2.max(*px);
                bounds.3 = bounds.3.max(*py);
            }
        }
        assert!((drawn.0 + bounds.0 - screen.x).abs() < 0.01);
        assert!((drawn.1 + bounds.1 - screen.y).abs() < 0.01);
        assert!((drawn.0 + bounds.2 - screen.right()).abs() < 0.01);
        assert!((drawn.1 + bounds.3 - screen.bottom()).abs() < 0.01);
    }

    #[test]
    fn check_box_squircle_matches_the_requested_visual_radius() {
        let path = squircle_path(0.0, 0.0, 18.0, 18.0, 3.0);
        let closest = path
            .iter()
            .filter_map(|command| match command {
                PathCommand::MoveTo(x, y) | PathCommand::LineTo(x, y) => Some((*x, *y)),
                _ => None,
            })
            .map(|(x, y)| (x * x + y * y).sqrt())
            .fold(f32::MAX, f32::min);
        let expected = (std::f32::consts::SQRT_2 - 1.0) * 3.0;
        assert!(
            (closest - expected).abs() < 0.05,
            "45° 切角应对应 3px 圆弧：{closest} vs {expected}"
        );
    }

    #[test]
    fn check_box_keeps_physical_size_and_border_at_higher_dpi() {
        let mut view = View::new(80.0, 60.0);
        view.set_dpi(144);
        view.check_box("box", CheckBoxStyle::default());
        let document = view.build(measure);

        let mut paths = document
            .elements
            .iter()
            .filter_map(|element| {
                let Element::Path { commands, .. } = element else {
                    return None;
                };
                let bounds = commands.iter().fold(
                    (f32::MAX, f32::MAX, f32::MIN, f32::MIN),
                    |(min_x, min_y, max_x, max_y), command| match command {
                        PathCommand::MoveTo(x, y) | PathCommand::LineTo(x, y) => {
                            (min_x.min(*x), min_y.min(*y), max_x.max(*x), max_y.max(*y))
                        }
                        PathCommand::QuadTo(_, _, x, y)
                        | PathCommand::CubicTo(_, _, _, _, x, y) => {
                            (min_x.min(*x), min_y.min(*y), max_x.max(*x), max_y.max(*y))
                        }
                        PathCommand::Close => (min_x, min_y, max_x, max_y),
                    },
                );
                Some(bounds)
            })
            .collect::<Vec<_>>();
        paths.sort_by(|a, b| a.0.total_cmp(&b.0));
        let [outer, inner] = paths.as_slice() else {
            panic!("未选中应只有外框和内圈两条路径");
        };
        assert!(
            (outer.2 - outer.0 - 12.0).abs() < 0.01,
            "18 物理像素 = 12 点"
        );
        assert!(
            (inner.0 - outer.0 - 2.0 / 3.0).abs() < 0.01,
            "边框 1 物理像素"
        );
        assert!((outer.2 - inner.2 - 2.0 / 3.0).abs() < 0.01);
        let Some(Region {
            shape: HitShape::RoundRect { width, radius, .. },
            ..
        }) = document.regions.first()
        else {
            panic!("命中区域应是圆角矩形");
        };
        assert!((*width - 12.0).abs() < 0.01);
        assert!((*radius - 8.0 / 1.5).abs() < 0.01, "圆角按物理像素换算");
    }

    /// 面板里的元素先画背景，再画子项。
    #[test]
    fn panels_draw_before_their_children() {
        let mut view = View::new(200.0, 120.0);
        view.panel(PanelStyle::default(), |ui| {
            ui.label("里面", LabelStyle::default());
        });
        let document = view.build(measure);
        assert!(matches!(document.elements[0], Element::Rect { .. }));
        assert!(matches!(document.elements[1], Element::Text { .. }));
    }

    #[test]
    fn panel_border_draws_a_ring_after_the_background() {
        let border = Color::rgb(0x11, 0x22, 0x33);
        let mut view = View::new(200.0, 120.0);
        view.panel(
            PanelStyle {
                border_width: 2.0,
                border_color: border,
                ..PanelStyle::default()
            },
            |_| {},
        );
        let document = view.build(measure);
        assert!(matches!(document.elements[0], Element::Rect { .. }));
        let Element::Path { commands, color } = &document.elements[1] else {
            panic!("边框应画成 Path");
        };
        assert_eq!(*color, border);
        assert!(!commands.is_empty());
    }

    #[test]
    fn panel_border_stays_physical_pixels_at_higher_dpi() {
        let scale = 1.5;
        let border = Color::rgb(0x11, 0x22, 0x33);
        let mut view = View::new(200.0, 120.0);
        view.set_dpi(144);
        view.panel(
            PanelStyle {
                border_width: 1.0,
                border_color: border,
                radius: 0.0,
                ..PanelStyle::default()
            },
            |_| {},
        );
        let document = view.build(measure);
        let Element::Path { commands, .. } = &document.elements[1] else {
            panic!("边框应画成 Path");
        };
        let close = commands
            .iter()
            .position(|command| matches!(command, PathCommand::Close))
            .expect("外圈应闭合");
        let bounds = |commands: &[PathCommand]| {
            commands.iter().fold(
                (f32::MAX, f32::MAX, f32::MIN, f32::MIN),
                |(min_x, min_y, max_x, max_y), command| match command {
                    PathCommand::MoveTo(x, y) | PathCommand::LineTo(x, y) => {
                        (min_x.min(*x), min_y.min(*y), max_x.max(*x), max_y.max(*y))
                    }
                    PathCommand::QuadTo(_, _, x, y) | PathCommand::CubicTo(_, _, _, _, x, y) => {
                        (min_x.min(*x), min_y.min(*y), max_x.max(*x), max_y.max(*y))
                    }
                    PathCommand::Close => (min_x, min_y, max_x, max_y),
                },
            )
        };
        let (outer_commands, inner_commands) = commands.split_at(close + 1);
        let outer = bounds(outer_commands);
        let inner = bounds(inner_commands);
        assert!(
            ((inner.0 - outer.0) * scale - 1.0).abs() < 0.01,
            "左边框 1 物理像素"
        );
        assert!(
            ((outer.2 - inner.2) * scale - 1.0).abs() < 0.01,
            "右边框 1 物理像素"
        );
    }

    #[test]
    fn panel_without_border_draws_only_the_background() {
        let mut view = View::new(200.0, 120.0);
        view.panel(PanelStyle::default(), |_| {});
        let document = view.build(measure);
        assert_eq!(document.elements.len(), 1);
        assert!(matches!(document.elements[0], Element::Rect { .. }));
    }

    #[test]
    fn list_box_emits_rows_and_row_regions() {
        let mut view = View::new(300.0, 200.0);
        let items = [
            ListItem::new("a").action("row-a"),
            ListItem::new("b").detail("x").action("row-b"),
        ];
        view.list_box(
            "list",
            &items,
            ListBoxStyle::with_height(120.0),
            ListBoxState {
                selected: vec![1],
                ..ListBoxState::default()
            },
        );
        let document = view.build(measure);
        let Some(Element::ListBox(list)) = document
            .elements
            .iter()
            .find(|element| matches!(element, Element::ListBox(_)))
        else {
            panic!("应生成列表盒元素");
        };
        assert_eq!(list.region_name, "list");
        assert_eq!(list.row_count, 2);
        assert_eq!(list.selected_index, 1);
        let names: Vec<&str> = document
            .regions
            .iter()
            .map(|region| region.name.as_str())
            .collect();
        assert_eq!(names, ["row-a", "row-b"]);
    }

    #[test]
    fn list_box_multiple_selection_marks_each_selected_row() {
        let mut view = View::new(300.0, 200.0);
        let items = [ListItem::new("a"), ListItem::new("b"), ListItem::new("c")];
        view.list_box(
            "list",
            &items,
            ListBoxStyle::with_height(120.0),
            ListBoxState {
                selected: vec![0, 2],
                multiple: true,
                ..ListBoxState::default()
            },
        );
        let document = view.build(measure);
        let Some(Element::ListBox(list)) = document
            .elements
            .iter()
            .find(|element| matches!(element, Element::ListBox(_)))
        else {
            panic!("应生成列表盒元素");
        };
        assert_eq!(list.selected_index, -1, "复选不用单选下标");
        assert!(list.checkbox.is_some(), "复选模式应显示左侧复选框");
        assert!(list.rows[0].selected);
        assert!(!list.rows[1].selected);
        assert!(list.rows[2].selected);
        assert!(
            list.rows[0].selected_elements.is_empty(),
            "复选不改变文字高亮"
        );
        assert!(
            list.rows[0].selected_background.is_none(),
            "复选不画选中底色"
        );
        assert!(list.rows[0].checkbox_progress >= 1.0);
        assert!(list.rows[1].selected_elements.is_empty());
        assert!(list.rows[1].selected_background.is_none());
        assert!(list.rows[1].checkbox_progress <= 0.0);
    }

    #[test]
    fn text_list_filters_and_emits_row_regions() {
        let mut view = View::new(300.0, 200.0);
        let items: Vec<String> = ["张伟", "李娜", "张伟明"]
            .iter()
            .map(|text| (*text).to_owned())
            .collect();
        let style = Theme::default().text_list();
        view.text_list(
            "names",
            &items,
            "张伟",
            true,
            style,
            TextListState {
                selected: Some(2),
                scroll: ScrollHandle::default(),
                h_scroll: ScrollHandle::default(),
            },
        );
        let document = view.build(measure);
        let Some(Element::ListBox(list)) = document
            .elements
            .iter()
            .find(|element| matches!(element, Element::ListBox(_)))
        else {
            panic!("应生成列表元素");
        };
        assert_eq!(list.row_count, 2, "「李娜」被过滤掉");
        assert_eq!(list.selected_index, 1, "张伟明 是可见行里的第 2 行");
        assert!(
            (list.height - style.auto_height(2)).abs() < 0.01,
            "自动高度"
        );
        assert!(!list.scrollbar_visible());
        let names: Vec<&str> = document
            .regions
            .iter()
            .map(|region| region.name.as_str())
            .collect();
        assert_eq!(names, ["names#0", "names#2"], "区域带的是原下标");
    }

    #[test]
    fn text_list_fixed_height_keeps_a_scrollbar() {
        let mut view = View::new(300.0, 200.0);
        let items: Vec<String> = (0..10).map(|index| format!("第 {index} 项")).collect();
        let mut style = Theme::default().text_list();
        style.auto_height = false;
        style.height = Some(60.0);
        style.row_height = 20.0;
        view.text_list(
            "recent",
            &items,
            "",
            false,
            style,
            TextListState {
                selected: None,
                scroll: ScrollHandle::new(30.0),
                h_scroll: ScrollHandle::default(),
            },
        );
        let document = view.build(measure);
        let Some(Element::ListBox(list)) = document
            .elements
            .iter()
            .find(|element| matches!(element, Element::ListBox(_)))
        else {
            panic!("应生成列表元素");
        };
        assert!((list.height - 60.0).abs() < 0.01, "固定视口");
        assert!(list.scrollbar_visible());
        assert!(list.auto_item_gap_averaging, "文本列表也要平均行间隙");
        assert!((list.scroll_offset - 30.0).abs() < 0.01);
    }

    #[test]
    fn list_scrollbars_register_shared_scroll_targets() {
        let items: Vec<String> = (0..10)
            .map(|index| {
                if index == 0 {
                    "一个特别特别长的人名用字测试文本，用来看横向滚动".to_owned()
                } else {
                    format!("第 {index} 项")
                }
            })
            .collect();
        let mut style = Theme::default().text_list();
        style.auto_height = false;
        style.height = Some(60.0);
        style.row_height = 20.0;
        style.width = Some(90.0);
        style.allow_text_wrapping = false;
        let state = TextListState::default();
        let build = |state: TextListState| {
            let mut view = View::new(300.0, 200.0);
            view.text_list("recent", &items, "", false, style, state);
            view.build(measure)
        };
        let document = build(state.clone());
        let vertical = document
            .scroll_targets
            .iter()
            .find(|target| target.axis == ScrollAxis::Vertical)
            .expect("竖向滚动目标");
        assert!(
            document
                .scroll_targets
                .iter()
                .any(|target| target.axis == ScrollAxis::Horizontal)
        );
        assert!(vertical.contains(vertical.track.0, vertical.track.1));
        assert_eq!(vertical.name, "recent");
        assert!(vertical.smooth, "列表 / 文本列表滚轮应走平滑动画");

        // 句柄是共享的：写进去的偏移下一帧能被视图层读到。
        vertical.handle.set(25.0);
        let document = build(state);
        let Some(Element::ListBox(list)) = document
            .elements
            .iter()
            .find(|element| matches!(element, Element::ListBox(_)))
        else {
            panic!("应生成列表元素");
        };
        assert!((list.scroll_offset - 25.0).abs() < 0.01);
    }

    #[test]
    fn text_list_auto_height_leaves_room_for_the_horizontal_bar() {
        let mut view = View::new(300.0, 200.0);
        let items = vec![
            "很长很长很长很长很长很长很长很长很长很长很长很长很长很长很长很长很长很长很长很长很长很长很长很长很长很长很长很长很长".to_owned(),
        ];
        let style = cloud_ui_render::TextListStyle {
            allow_text_wrapping: false,
            ..Theme::default().text_list()
        };
        view.text_list("long", &items, "", false, style, TextListState::default());
        let document = view.build(measure);
        let Some(Element::ListBox(list)) = document
            .elements
            .iter()
            .find(|element| matches!(element, Element::ListBox(_)))
        else {
            panic!("应生成列表元素");
        };
        assert!(list.h_scrollbar_visible(), "长文本 + 不截断要出水平条");
        assert!(!list.scrollbar_visible(), "自动高度已经给水平条留了位置");
        assert!(
            (list.height - (style.auto_height(1) + 8.0)).abs() < 0.01,
            "{}",
            list.height
        );
    }

    #[test]
    fn list_box_long_rows_get_a_horizontal_scroll_target() {
        let items =
            [ListItem::new("这是一个特别特别长的标题，用来触发底部水平滚动条").detail("detail")];
        let state = ListBoxState::default();
        let build = |state: ListBoxState| {
            let mut view = View::new(200.0, 200.0);
            view.list_box("list", &items, ListBoxStyle::with_height(60.0), state);
            view.build(measure)
        };
        let document = build(state.clone());
        let target = document
            .scroll_targets
            .iter()
            .find(|target| target.name == "list" && target.axis == ScrollAxis::Horizontal)
            .expect("应登记水平滚动目标");
        assert!(target.max > 0.0);

        // 句柄共享：写进去的偏移下一帧能作用到行上。
        target.handle.set(20.0);
        let document = build(state);
        let Some(Element::ListBox(list)) = document
            .elements
            .iter()
            .find(|element| matches!(element, Element::ListBox(_)))
        else {
            panic!("应生成列表盒元素");
        };
        assert!((list.h_scroll_offset - 20.0).abs() < 0.01);
    }

    #[test]
    fn list_box_hover_uses_local_pointer() {
        let items = [ListItem::new("a"), ListItem::new("b"), ListItem::new("c")];
        let mut view = View::new(300.0, 240.0);
        view.spacer(0.0, 50.0);
        view.list_box(
            "list",
            &items,
            ListBoxStyle::with_height(120.0),
            ListBoxState {
                selected: Vec::new(),
                scroll: ScrollHandle::default(),
                h_scroll: ScrollHandle::default(),
                ..ListBoxState::default()
            },
        );
        view.pointer(10.0, 60.0);
        let document = view.build(measure);
        let Some(Element::ListBox(list)) = document
            .elements
            .iter()
            .find(|element| matches!(element, Element::ListBox(_)))
        else {
            panic!("应生成列表盒元素");
        };
        assert_eq!(list.hovered_index, Some(0));
    }

    #[test]
    fn list_box_hover_outside_is_none() {
        let items = [ListItem::new("a"), ListItem::new("b")];
        let mut view = View::new(300.0, 240.0);
        view.spacer(0.0, 50.0);
        view.list_box(
            "list",
            &items,
            ListBoxStyle::with_height(120.0),
            ListBoxState {
                selected: Vec::new(),
                scroll: ScrollHandle::default(),
                h_scroll: ScrollHandle::default(),
                ..ListBoxState::default()
            },
        );
        view.pointer(10.0, 200.0);
        let document = view.build(measure);
        let Some(Element::ListBox(list)) = document
            .elements
            .iter()
            .find(|element| matches!(element, Element::ListBox(_)))
        else {
            panic!("应生成列表盒元素");
        };
        assert_eq!(list.hovered_index, None);
    }

    #[test]
    fn theme_styles_share_colors() {
        let theme = Theme::default();
        assert_eq!(theme.text_edit().fill, Some(theme.surface));
        assert_eq!(theme.button().background, theme.accent);
        assert_eq!(theme.list_box(100.0).selection, theme.accent);
        assert_eq!(theme.label().color, theme.text);
    }

    #[test]
    fn scrollable_page_clips_children_and_reports_metrics() {
        let mut view = View::new(200.0, 100.0);
        view.scrollable_page(
            "log",
            ScrollablePageStyle::with_height(50.0),
            ScrollablePageState {
                offset: ScrollHandle::new(20.0),
            },
            |ui| {
                for index in 0..4 {
                    ui.label(format!("line {index}"), LabelStyle::default());
                }
            },
        );
        let document = view.build(measure);
        let Some(Element::SelfDrawingPanel(panel)) = document
            .elements
            .iter()
            .find(|element| matches!(element, Element::SelfDrawingPanel(panel) if panel.clip))
        else {
            panic!("应生成裁剪面板");
        };
        let Some(Element::SelfDrawingPanel(client)) = panel
            .children
            .iter()
            .find(|element| matches!(element, Element::SelfDrawingPanel(panel) if panel.clip))
        else {
            panic!("应生成客户区面板");
        };
        assert_eq!((client.x, client.y), (4.0, 4.0));
        assert_eq!(client.height, 42.0);
        let Element::Text { y, .. } = &client.children[0] else {
            panic!("第一个子元素应是文字");
        };
        assert!((*y + 20.0).abs() < 0.01, "滚动偏移应作用到子元素");
        let target = document
            .scroll_targets
            .iter()
            .find(|target| target.name == "log")
            .expect("应登记可滚动页面的滚动目标");
        assert_eq!(target.axis, ScrollAxis::Vertical);
        assert!(target.smooth, "可滚动页面滚轮应走平滑动画");
        assert!(target.max > 0.0);
        assert!(target.contains(target.track.0, target.track.1));
        let metrics = view.scrollable_page_metrics("log").expect("应记录滚动范围");
        assert_eq!(metrics.viewport_height, 42.0);
        assert_eq!(metrics.rect, Rect::new(4.0, 4.0, 184.0, 42.0));
        assert!(metrics.content_height > metrics.viewport_height);
        assert!(metrics.max_scroll() > 0.0);
        assert!(
            (target.step - (metrics.max_scroll() * 0.1).max(1.0)).abs() < 0.01,
            "滚轮按滚动条百分比，而不是可见高度：step={}",
            target.step
        );
    }

    #[test]
    fn scrollable_page_moves_and_clips_regions() {
        let mut view = View::new(200.0, 100.0);
        view.scrollable_page(
            "page",
            ScrollablePageStyle::with_height(80.0),
            ScrollablePageState {
                offset: ScrollHandle::new(10.0),
            },
            |ui| {
                ui.spacer(0.0, 50.0);
                ui.button("ok", "确定", ButtonStyle::default());
                ui.spacer(0.0, 100.0);
            },
        );
        let document = view.build(measure);
        let region = document
            .regions
            .iter()
            .find(|region| region.name == "ok")
            .expect("按钮区域应保留");
        let HitShape::RoundRect { y, .. } = region.shape else {
            panic!("按钮区域应是圆角矩形");
        };
        assert!((y - 52.0).abs() < 0.01, "区域应按滚动偏移上移：y={y}");
    }

    #[test]
    fn scrollable_page_drops_regions_outside_the_viewport() {
        let mut view = View::new(200.0, 100.0);
        view.scrollable_page(
            "page",
            ScrollablePageStyle::with_height(40.0),
            ScrollablePageState {
                offset: ScrollHandle::new(60.0),
            },
            |ui| {
                ui.button("hidden", "上面", ButtonStyle::default());
                ui.spacer(0.0, 40.0);
                ui.button("visible", "下面", ButtonStyle::default());
            },
        );
        let document = view.build(measure);
        assert!(
            !document
                .regions
                .iter()
                .any(|region| region.name == "hidden")
        );
        assert!(
            document
                .regions
                .iter()
                .any(|region| region.name == "visible")
        );
    }

    #[test]
    fn list_box_scroll_keeps_rows_complete_and_gaps_even() {
        let mut view = View::new(300.0, 160.0);
        let items: Vec<ListItem> = (0..12)
            .map(|index| ListItem::new(format!("行 {index}")))
            .collect();
        view.list_box(
            "log",
            &items,
            ListBoxStyle::with_height(110.0),
            ListBoxState {
                selected: Vec::new(),
                scroll: ScrollHandle::new(40.0),
                ..ListBoxState::default()
            },
        );
        let document = view.build(measure);
        let Some(Element::ListBox(list)) = document
            .elements
            .iter()
            .find(|element| matches!(element, Element::ListBox(_)))
        else {
            panic!("应生成列表盒元素");
        };
        assert!(list.auto_item_gap_averaging, "可见行应平均分布剩余高度");
        let viewport = list.viewport_height();
        let visible: Vec<(f32, f32)> = list
            .rows
            .iter()
            .filter_map(|row| list.row_view_top(row).map(|top| (top, row.height)))
            .collect();
        assert!(visible.len() >= 2, "至少应显示两整行");
        for (top, height) in &visible {
            assert!(*top >= -0.01, "行顶被裁：{top}");
            assert!(top + height <= viewport + 0.01, "行底被裁：{top}+{height}");
        }
        let gap = visible[1].0 - (visible[0].0 + visible[0].1);
        assert!(gap >= list.gap, "间隙不应小于样式 gap：{gap}");
    }

    #[test]
    fn a_row_with_flex_spacer_keeps_its_height() {
        let mut view = View::new(400.0, 400.0);
        view.column(StackStyle::gap(10.0), |ui| {
            ui.row(StackStyle::gap(4.0), |row| {
                row.label("a", LabelStyle::default());
                row.flex_spacer();
                row.label("b", LabelStyle::default());
            });
            ui.label("after", LabelStyle::default());
        });
        let document = view.build(measure);
        let after = document
            .elements
            .iter()
            .find_map(|element| match element {
                Element::Text { text, y, .. } if text == "after" => Some(*y),
                _ => None,
            })
            .expect("after");
        assert!(after < 80.0, "after y={after}");
    }

    #[test]
    fn title_bar_buttons_are_regions() {
        let mut view = View::new(410.0, 100.0);
        view.title_bar(
            "t",
            TitleBarStyle::default(),
            false,
            TitleBarButtons::default(),
        );
        let document = view.build(measure);
        let names: Vec<&str> = document
            .regions
            .iter()
            .map(|region| region.name.as_str())
            .collect();
        assert_eq!(names, [MINIMIZE_ACTION, MAXIMIZE_ACTION, CLOSE_ACTION]);
        let close = &document.regions[2];
        let HitShape::RoundRect { x, y, .. } = close.shape else {
            panic!("图标按钮区域应是圆角矩形");
        };
        assert!((x - 410.0 + 6.0 + 38.0).abs() < 0.01, "close x={x}");
        assert!((y - 4.0).abs() < 0.01, "close y={y}");
    }

    #[test]
    fn title_bar_buttons_can_be_hidden() {
        let mut view = View::new(410.0, 100.0);
        view.title_bar(
            "t",
            TitleBarStyle::default(),
            false,
            TitleBarButtons {
                show_minimize: false,
                show_maximize: false,
                show_close: false,
            },
        );
        assert!(view.build(measure).regions.is_empty());

        let mut view = View::new(410.0, 100.0);
        view.title_bar(
            "t",
            TitleBarStyle::default(),
            false,
            TitleBarButtons {
                show_minimize: false,
                show_maximize: false,
                show_close: true,
            },
        );
        let document = view.build(measure);
        let names: Vec<&str> = document
            .regions
            .iter()
            .map(|region| region.name.as_str())
            .collect();
        assert_eq!(names, [CLOSE_ACTION]);
    }

    #[test]
    fn title_bar_uses_pixel_glyphs_and_svg_close() {
        let mut view = View::new(410.0, 100.0);
        view.title_bar(
            "t",
            TitleBarStyle::default(),
            false,
            TitleBarButtons::default(),
        );
        let document = view.build(measure);
        let mut glyphs = Vec::new();
        let mut svgs = Vec::new();
        for element in &document.elements {
            match element {
                Element::WindowIcon { glyph, color, .. } => glyphs.push((*glyph, *color)),
                Element::Svg { source, tint, .. } => svgs.push((source.as_str(), *tint)),
                _ => {}
            }
        }
        assert_eq!(
            glyphs.iter().map(|(glyph, _)| *glyph).collect::<Vec<_>>(),
            [WindowGlyph::Minimize, WindowGlyph::Maximize]
        );
        assert_eq!(svgs.len(), 1);
        let (close, tint) = svgs[0];
        assert!(close.contains("fill=\"currentColor\""));
        assert!(close.contains("color=\"#"));
        assert!(!close.contains("shape-rendering=\"crispEdges\""));
        assert!(tint.is_none());

        let mut view = View::new(410.0, 100.0);
        view.title_bar(
            "t",
            TitleBarStyle::default(),
            true,
            TitleBarButtons::default(),
        );
        let document = view.build(measure);
        let glyphs: Vec<WindowGlyph> = document
            .elements
            .iter()
            .filter_map(|element| match element {
                Element::WindowIcon { glyph, .. } => Some(*glyph),
                _ => None,
            })
            .collect();
        assert_eq!(glyphs, [WindowGlyph::Minimize, WindowGlyph::Restore]);
    }

    #[test]
    fn title_bar_svg_fallback_keeps_crisp_and_current_color() {
        let style = TitleBarStyle {
            pixel_icons: false,
            ..TitleBarStyle::default()
        };
        let mut view = View::new(410.0, 100.0);
        view.title_bar("t", style, false, TitleBarButtons::default());
        let document = view.build(measure);
        let icons: Vec<(&str, Option<Color>)> = document
            .elements
            .iter()
            .filter_map(|element| match element {
                Element::Svg { source, tint, .. } => Some((source.as_str(), *tint)),
                _ => None,
            })
            .collect();
        assert_eq!(icons.len(), 3);
        assert!(icons[0].0.contains("shape-rendering=\"crispEdges\""));
        assert!(icons[1].0.contains("shape-rendering=\"crispEdges\""));
        assert!(!icons[2].0.contains("shape-rendering=\"crispEdges\""));
        assert!(icons.iter().all(|(source, tint)| {
            source.contains("fill=\"currentColor\"")
                && source.contains("color=\"#")
                && tint.is_none()
        }));
    }

    #[test]
    fn title_bar_icon_color_follows_theme() {
        let icon_color = |style: TitleBarStyle| {
            let mut view = View::new(410.0, 100.0);
            view.title_bar("t", style, false, TitleBarButtons::default());
            let document = view.build(measure);
            document
                .elements
                .iter()
                .find_map(|element| match element {
                    Element::WindowIcon { color, .. } => Some(*color),
                    _ => None,
                })
                .unwrap()
        };
        let style = Theme::default().title_bar();
        assert_eq!(icon_color(style), style.icon.icon);
    }

    #[test]
    fn title_bar_hover_colors_are_per_button() {
        let style = TitleBarStyle {
            minimize_hover_background: Color::rgb(1, 2, 3),
            minimize_hover_icon: Color::rgb(4, 5, 6),
            maximize_hover_background: Color::rgb(7, 8, 9),
            maximize_hover_icon: Color::rgb(10, 11, 12),
            close_hover_background: Color::rgb(13, 14, 15),
            close_hover_icon: Color::rgb(16, 17, 18),
            ..TitleBarStyle::default()
        };
        let build = |pointer: Option<(f32, f32)>| {
            let render = || {
                let mut view = View::new(410.0, 100.0);
                view.title_bar("t", style, false, TitleBarButtons::default());
                if let Some((x, y)) = pointer {
                    view.pointer(x, y);
                }
                view.build(measure)
            };
            if pointer.is_some() {
                // 悬停是过渡动画：先把动画跑起来，睡过过渡时长再取最终颜色。
                let _ = render();
                std::thread::sleep(Duration::from_millis(150));
            }
            render()
        };
        let regions = build(None).regions;
        let center = |name: &str| {
            let region = regions.iter().find(|region| region.name == name).unwrap();
            match region.shape {
                HitShape::RoundRect {
                    x,
                    y,
                    width,
                    height,
                    ..
                } => (x + width * 0.5, y + height * 0.5),
                _ => panic!("标题栏按钮应是圆角矩形"),
            }
        };

        let document = build(Some(center(MINIMIZE_ACTION)));
        assert!(document.elements.iter().any(|element| matches!(
            element,
            Element::Rect { color, .. } if *color == style.minimize_hover_background
        )));
        assert!(document.elements.iter().any(|element| matches!(
            element,
            Element::WindowIcon {
                color,
                glyph: WindowGlyph::Minimize,
                ..
            } if *color == style.minimize_hover_icon
        )));

        let document = build(Some(center(MAXIMIZE_ACTION)));
        assert!(document.elements.iter().any(|element| matches!(
            element,
            Element::Rect { color, .. } if *color == style.maximize_hover_background
        )));
        assert!(document.elements.iter().any(|element| matches!(
            element,
            Element::WindowIcon {
                color,
                glyph: WindowGlyph::Maximize,
                ..
            } if *color == style.maximize_hover_icon
        )));

        let document = build(Some(center(CLOSE_ACTION)));
        assert!(document.elements.iter().any(|element| matches!(
            element,
            Element::Rect { color, .. } if *color == style.close_hover_background
        )));
        // 关闭按钮用 SVG，悬停色写进根节点的 `color`。
        assert!(document.elements.iter().any(|element| matches!(
            element,
            Element::Svg { source, .. } if source.contains("#101112")
        )));
    }

    #[test]
    fn hit_surface_regions_come_after_page_controls() {
        let mut view = View::new(200.0, 200.0);
        view.button("under", "下", ButtonStyle::default());
        let overlay = view.overlay_layer(|ui| {
            let surface = ui.hit_surface("surface");
            ui.set_position_absolute(surface, 10.0, 20.0);
            ui.set_width(surface, 80.0);
            ui.set_height(surface, 30.0);
        });
        let _ = overlay;
        let document = view.build(measure);

        let names: Vec<&str> = document
            .regions
            .iter()
            .map(|region| region.name.as_str())
            .collect();
        let under = names
            .iter()
            .position(|name| *name == "under")
            .expect("普通按钮");
        let surface = names
            .iter()
            .position(|name| *name == "surface")
            .expect("面板表面");
        assert!(surface > under, "表面必须后登记才能盖住下层");

        let region = &document.regions[surface];
        let HitShape::Rect(rect) = region.shape else {
            panic!("表面应是矩形");
        };
        assert_eq!(
            (rect.x, rect.y, rect.width, rect.height),
            (10.0, 20.0, 80.0, 30.0)
        );
    }

    #[test]
    fn collapsed_active_panel_is_a_capsule() {
        let mut view = View::new(300.0, 200.0);
        view.active_panel(
            "p",
            ActivePanelStyle::from_theme(&Theme::default(), "标题"),
            Rect::new(20.0, 30.0, 200.0, 100.0),
            true,
            ScrollablePageState::default(),
            1.0,
            |_| {},
        );
        let document = view.build(measure);
        let panel = document
            .elements
            .iter()
            .find_map(|element| match element {
                Element::SelfDrawingPanel(panel)
                    if (panel.x, panel.y, panel.width, panel.height)
                        == (20.0, 30.0, COLLAPSED_WIDTH, COLLAPSED_HEIGHT) =>
                {
                    Some(panel)
                }
                _ => None,
            })
            .expect("胶囊");
        assert_eq!(panel.x, 20.0);
        assert_eq!(panel.y, 30.0);
        assert_eq!(panel.width, COLLAPSED_WIDTH);
        assert_eq!(panel.height, COLLAPSED_HEIGHT);
        assert!(
            document
                .regions
                .iter()
                .any(|region| region.name == "p/__surface")
        );
    }

    #[test]
    fn expanded_active_panel_draws_a_full_border() {
        let mut view = View::new(300.0, 200.0);
        view.active_panel(
            "p",
            ActivePanelStyle::from_theme(&Theme::default(), "面板"),
            Rect::new(20.0, 30.0, 200.0, 100.0),
            false,
            ScrollablePageState::default(),
            1.0,
            |ui| {
                ui.label("内容", LabelStyle::default());
            },
        );
        let document = view.build(measure);
        let border = document
            .elements
            .iter()
            .find_map(|element| match element {
                Element::SelfDrawingPanel(panel)
                    if (panel.x, panel.y, panel.width, panel.height)
                        == (20.0, 30.0, 200.0, 100.0) =>
                {
                    Some(panel)
                }
                _ => None,
            })
            .expect("展开面板应有整圈边框");
        assert!(
            border
                .children
                .iter()
                .any(|element| matches!(element, Element::Path { .. })),
            "边框应是一条圆角环"
        );
    }
}
