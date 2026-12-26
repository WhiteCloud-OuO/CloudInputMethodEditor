//! 自绘文本编辑框的样式、几何与绘制。
//!
//! 编辑状态在 [`cloud_ui_text::Editor`]，`AppLayout` 或 [`crate::TextEditField`] 负责焦点 / 键鼠 / IME；
//! 这里只把文字、选区、光标和背景画成文档元素。

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use cloud_ui_core::Rect;
use cloud_ui_render::{
    CONTROL_RADIUS, Color, Element, FontSlot, SCROLLBAR_INSET, SCROLLBAR_MIN_THUMB_RATIO,
    SCROLLBAR_THICKNESS, SCROLLBAR_THUMB_COLOR, SCROLLBAR_TRACK_COLOR, ScrollAxis, ScrollHandle,
    ScrollTarget, scrollbar_max_length,
};
use cloud_ui_text::{Editor, LayoutStyle, TextLayout, TextType};

use super::TextShaper;

/// 自绘编辑框在窗口里的几何与最近一次布局，供 `AppLayout` 做点击命中。
#[derive(Debug)]
pub struct TextGeometry {
    /// 控件外框（窗口坐标）。
    pub rect: Cell<Rect>,
    /// 文字内容区（窗口坐标，多行时已扣掉滚动条）。
    pub content: Cell<Rect>,
    /// 最近一次布局；点击时用 `hit_test`。
    pub layout: RefCell<Option<TextLayout>>,
    /// 多行编辑框的竖向滚动偏移（点）。
    pub scroll: ScrollHandle,
    /// 最大竖向滚动量；`0` = 不需要滚动。
    pub scroll_max: Cell<f32>,
    /// 滚动条轨道（窗口坐标）；不可滚动时为零矩形。
    pub scrollbar: Cell<Rect>,
    /// 滚动条滑块（窗口坐标）。
    pub scroll_thumb: Cell<Rect>,
    /// 多行编辑框的横向滚动偏移（点）。
    pub scroll_x: ScrollHandle,
    /// 最大横向滚动量；`0` = 不需要滚动。
    pub scroll_max_x: Cell<f32>,
    /// 横向滚动条轨道（窗口坐标）。
    pub scrollbar_h: Cell<Rect>,
    /// 横向滚动条滑块（窗口坐标）。
    pub scroll_thumb_h: Cell<Rect>,
    /// 下一次排版是否把光标滚进可见区；用户手动滚动后置 `false`。
    pub follow_caret: Cell<bool>,
}

impl Default for TextGeometry {
    fn default() -> Self {
        Self {
            rect: Cell::new(Rect::default()),
            content: Cell::new(Rect::default()),
            layout: RefCell::new(None),
            scroll: ScrollHandle::new(0.0),
            scroll_max: Cell::new(0.0),
            scrollbar: Cell::new(Rect::default()),
            scroll_thumb: Cell::new(Rect::default()),
            scroll_x: ScrollHandle::new(0.0),
            scroll_max_x: Cell::new(0.0),
            scrollbar_h: Cell::new(Rect::default()),
            scroll_thumb_h: Cell::new(Rect::default()),
            follow_caret: Cell::new(false),
        }
    }
}

impl TextGeometry {
    /// 窗口坐标 → 内容区局部坐标（已加上滚动偏移）；点在编辑框外时为 `None`。
    pub fn content_position(&self, point: (f32, f32)) -> Option<(f32, f32)> {
        let rect = self.content.get();
        if point.0 >= rect.x
            && point.0 < rect.x + rect.width
            && point.1 >= rect.y
            && point.1 < rect.y + rect.height
        {
            Some((
                point.0 - rect.x + self.scroll_x.get(),
                point.1 - rect.y + self.scroll.get(),
            ))
        } else {
            None
        }
    }

    /// 把点夹进内容区再换算成内容坐标；点击 / 拖选越出内边距时仍然定位到最近的光标位置。
    pub fn clamped_content_position(&self, point: (f32, f32)) -> Option<(f32, f32)> {
        let rect = self.content.get();
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return None;
        }
        Some((
            point.0.clamp(rect.x, rect.x + rect.width) - rect.x + self.scroll_x.get(),
            point.1.clamp(rect.y, rect.y + rect.height) - rect.y + self.scroll.get(),
        ))
    }

    /// 点是否落在滚动条上（拖动滑块时不要顺便移动光标）。
    pub fn on_scrollbar(&self, point: (f32, f32)) -> bool {
        let contains = |rect: Rect| {
            point.0 >= rect.x
                && point.0 < rect.x + rect.width
                && point.1 >= rect.y
                && point.1 < rect.y + rect.height
        };
        contains(self.scrollbar.get()) || contains(self.scrollbar_h.get())
    }
}

/// 文本编辑框的可接触性。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextAccessibility {
    /// 完全：可读、可写、可操作。
    #[default]
    Full,
    /// 只读：可读、可选中 / 复制 / 滚动，不能修改正文。
    ReadOnly,
    /// 禁用：不可聚焦、不可点击、不可输入，文字与边框转灰。
    Disabled,
}

impl TextAccessibility {
    /// 从 JSON / 数据绑定里的英文名解析；未知值返回 `None`。
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "full" => Some(Self::Full),
            "read_only" => Some(Self::ReadOnly),
            "disabled" => Some(Self::Disabled),
            _ => None,
        }
    }

    /// 是否允许修改正文（`Full`）。
    pub fn is_editable(self) -> bool {
        matches!(self, Self::Full)
    }

    /// 是否只能读、不能改（`ReadOnly` / `Disabled`）。
    pub fn is_read_only(self) -> bool {
        !self.is_editable()
    }

    /// 是否完全不接受交互。
    pub fn is_disabled(self) -> bool {
        matches!(self, Self::Disabled)
    }
}

/// 文本编辑框的绘制参数（点）。
#[derive(Debug, Clone)]
pub struct TextEditStyle {
    /// 编辑框总高度（点）。
    ///
    /// 单行 `text_edit` 忽略它：高度 = 字体行高 + 上下各一份「边框 + 圆角」间隙；
    /// 多行 `text_box` / `TextEditField::new_multiline` 用它作总高度。
    pub height: f32,
    pub radius: f32,

    /// 内部填充；`None` = 透明。
    pub fill: Option<Color>,

    /// 边框颜色；`None` = 渲染器缺省边框色。
    pub border: Option<Color>,

    /// 边框宽度（物理像素，缺省 1，不随 DPI 缩放）。
    pub border_width: f32,

    /// 正文颜色；`None` = 主题正文色。
    pub text_color: Option<Color>,

    /// 选区背景；`None` = 主题高亮色。
    pub selection_background: Option<Color>,

    /// 选区文字颜色；`None` = 主题高亮文字色。
    pub selection_color: Option<Color>,

    /// 插入符颜色；`None` = 正文颜色。
    pub caret_color: Option<Color>,

    pub size: f32,
    pub font: FontSlot,
    /// 覆盖 `font` 槽位解析出的字族；`None` = 跟随主题 / 槽位。
    pub family: Option<String>,
    /// 是否启用标准 / 上下文连字（`liga` / `clig` / `calt`）。
    ///
    /// 缺省 `false`；多行编辑框始终按它启用，单行只对纯文本 / 富文本生效。
    pub ligature: bool,
    /// 可接触性：完全 / 只读 / 禁用。
    pub accessibility: TextAccessibility,

    /// 空文本时显示的提示文字；空串 = 不显示。
    pub placeholder: String,

    /// 最多允许的 grapheme 数；`None` = 不限。
    pub max_length: Option<usize>,

    /// 文本类型（纯文本 / 数值 / 密码 / 富文本）；只对单行 `text_edit` 生效。
    ///
    /// 数值与密码不建 TSF / 输入法上下文；数值赋值会先 trim，整段不合法时保持原文本。
    pub text_type: TextType,

    /// 只允许 0-9 数字且数值落在范围内（含端点）；`Some` 时优先于 `text_type`，只对单行生效。
    pub integer_range: Option<(u32, u32)>,

    /// 自动换行；多行编辑框设为 `false` 时内容超宽会出现底部水平滚动条。
    pub auto_line_wrap: bool,

    /// 多行编辑框的行间额外间距，单位**物理像素**（缺省 6）；按窗口 DPI 换算成点。
    pub line_spacing: u16,

    /// 失去焦点时是否保留选中的文本；`false`（默认）= 取消选中，只留光标。
    pub keep_selection_on_blur: bool,

    /// 整个编辑框（边框 / 背景 / 文字 / 光标）的不透明度；`255` = 不透明。
    pub opacity: u8,

    /// 单行编辑框的固定总高度；`None` = 字体行高 + 上下间隙。
    pub single_line_height: Option<f32>,
}

impl Default for TextEditStyle {
    fn default() -> Self {
        Self {
            height: 34.0,
            radius: CONTROL_RADIUS,
            fill: Some(Color::rgb(24, 24, 30)),
            border: Some(Color::rgb(58, 58, 70)),
            border_width: 1.0,
            text_color: Some(Color::rgb(236, 236, 242)),
            selection_background: None,
            selection_color: None,
            caret_color: None,
            size: 14.0,
            font: FontSlot::Candidate,
            family: None,
            ligature: false,
            accessibility: TextAccessibility::Full,
            placeholder: String::new(),
            max_length: None,
            text_type: TextType::PureText,
            integer_range: None,
            auto_line_wrap: true,
            line_spacing: 6,
            keep_selection_on_blur: false,
            opacity: 255,
            single_line_height: None,
        }
    }
}

impl TextEditStyle {
    /// 固定高度 / 圆角的快捷构造。
    pub fn with_height(height: f32) -> Self {
        Self {
            height,
            ..Self::default()
        }
    }

    /// `ligature` 在当前编辑框是否真正生效。
    ///
    /// 多行始终按开关生效；单行只对纯文本 / 富文本生效。
    pub fn ligature_enabled(&self, multiline: bool) -> bool {
        self.ligature
            && (multiline || matches!(self.text_type, TextType::PureText | TextType::RichText))
    }
}

/// 单行编辑框的正文行高（点）：取实际字体的行高。
fn single_line_height(style: &TextEditStyle, shaper: &mut dyn TextShaper) -> f32 {
    let (_, font_height) = shaper.measure(
        "国",
        style.font,
        style.size,
        style.family.as_deref(),
        style.ligature,
    );
    font_height.max(style.size.max(1.0))
}

/// 边框线宽换算成点：`border_width` 按物理像素解释，不随 DPI 缩放；
/// 正的宽度至少占 1 物理像素，保证四边落在整像素上不糊成两列。
fn border_points(style: &TextEditStyle, scale: f32) -> f32 {
    let width = style.border_width.max(0.0);
    if width <= 0.0 {
        return 0.0;
    }
    width.round().max(1.0) / scale.max(f32::EPSILON)
}

/// 边框 + 圆角：文字四周各留这么多间隙（原间隙规则不变）。
fn control_gap(style: &TextEditStyle, scale: f32) -> f32 {
    border_points(style, scale) + style.radius.max(0.0)
}

pub(crate) fn measure(
    style: &TextEditStyle,
    constraints: cloud_ui_core::Constraints,
    multiline: bool,
    scale: f32,
    shaper: &mut dyn TextShaper,
) -> cloud_ui_core::Size {
    // 单行高度 = 字体行高 + 上下间隙；有固定高度时直接用固定值。多行仍用显式 `height`。
    let height = if multiline {
        style.height
    } else {
        style
            .single_line_height
            .unwrap_or_else(|| single_line_height(style, shaper) + control_gap(style, scale) * 2.0)
    };
    cloud_ui_core::Size::new(constraints.max_width, height.min(constraints.max_height))
}

/// 自绘单行编辑框：背景、边框、选区、文字、光标全部写成文档元素。
#[allow(clippy::too_many_arguments)]
pub(crate) fn add_self_drawn(
    elements: &mut Vec<Element>,
    rect: cloud_ui_core::Rect,
    local: cloud_ui_core::Rect,
    editor: &Rc<RefCell<Editor>>,
    geometry: &TextGeometry,
    style: &TextEditStyle,
    multiline: bool,
    focused: bool,
    caret_visible: bool,
    scale: f32,
    shaper: &mut dyn TextShaper,
) {
    add_self_drawn_impl(
        elements,
        rect,
        local,
        editor,
        geometry,
        style,
        multiline,
        focused,
        caret_visible,
        scale,
        shaper,
        true,
    );
}

/// 把多行编辑框的滚动条登记给窗口壳（拖滑块 / 滚轮都走 `ScrollTarget`）。
pub(crate) fn push_scroll_target(
    targets: &mut Vec<ScrollTarget>,
    name: &str,
    rect: cloud_ui_core::Rect,
    geometry: &TextGeometry,
    multiline: bool,
) {
    if !multiline {
        return;
    }
    let content = geometry.content.get();
    let area = (rect.x, rect.y, rect.width, rect.height);
    let max = geometry.scroll_max.get();
    if max > 0.0 {
        let track = geometry.scrollbar.get();
        let thumb = geometry.scroll_thumb.get();
        if track.width > 0.0 {
            targets.push(ScrollTarget {
                name: name.to_owned(),
                axis: ScrollAxis::Vertical,
                area,
                track: (track.x, track.y, track.width, track.height),
                thumb: (thumb.x, thumb.y, thumb.width, thumb.height),
                max,
                step: (content.height / 4.0).max(12.0),
                smooth: true,
                handle: geometry.scroll.clone(),
            });
        }
    }
    let max_x = geometry.scroll_max_x.get();
    if max_x > 0.0 {
        let track = geometry.scrollbar_h.get();
        let thumb = geometry.scroll_thumb_h.get();
        if track.height > 0.0 {
            targets.push(ScrollTarget {
                name: name.to_owned(),
                axis: ScrollAxis::Horizontal,
                area,
                track: (track.x, track.y, track.width, track.height),
                thumb: (thumb.x, thumb.y, thumb.width, thumb.height),
                max: max_x,
                step: (content.width / 4.0).max(12.0),
                smooth: false,
                handle: geometry.scroll_x.clone(),
            });
        }
    }
}

/// 只画文字 / 选区 / 光标（背景和边框由调用方画），用于下拉按钮这类复合控件。
#[allow(clippy::too_many_arguments)]
pub(crate) fn add_self_drawn_content(
    elements: &mut Vec<Element>,
    rect: cloud_ui_core::Rect,
    local: cloud_ui_core::Rect,
    editor: &Rc<RefCell<Editor>>,
    geometry: &TextGeometry,
    style: &TextEditStyle,
    multiline: bool,
    focused: bool,
    caret_visible: bool,
    scale: f32,
    shaper: &mut dyn TextShaper,
) {
    add_self_drawn_impl(
        elements,
        rect,
        local,
        editor,
        geometry,
        style,
        multiline,
        focused,
        caret_visible,
        scale,
        shaper,
        false,
    );
}

#[allow(clippy::too_many_arguments)]
fn add_self_drawn_impl(
    elements: &mut Vec<Element>,
    rect: cloud_ui_core::Rect,
    local: cloud_ui_core::Rect,
    editor: &Rc<RefCell<Editor>>,
    geometry: &TextGeometry,
    style: &TextEditStyle,
    multiline: bool,
    focused: bool,
    caret_visible: bool,
    scale: f32,
    shaper: &mut dyn TextShaper,
    chrome: bool,
) {
    let border = style.border.unwrap_or(Color::rgb(62, 62, 72));
    let fill = style.fill.unwrap_or(Color::rgb(24, 24, 30));
    let text_color = style.text_color.unwrap_or(Color::rgb(230, 230, 235));
    let selection_background = style
        .selection_background
        .unwrap_or(Color::rgba(80, 120, 220, 140));
    let selection_text = style.selection_color.unwrap_or(Color::rgb(255, 255, 255));
    let caret_color = style.caret_color.unwrap_or(text_color);
    let (border, fill, text_color, caret_color) = if style.accessibility.is_disabled() {
        (
            super::disabled_color(border),
            super::disabled_color(fill),
            super::disabled_color(text_color),
            super::disabled_color(caret_color),
        )
    } else {
        (border, fill, text_color, caret_color)
    };
    // 边框线宽按物理像素固定，换算成点后四边统一；外框与内填充在离屏层里按整像素吸附后宽度一致。
    let width = border_points(style, scale).min(local.width * 0.5);
    let inner = cloud_ui_core::Rect::new(
        local.x + width,
        local.y + width,
        (local.width - width * 2.0).max(1.0),
        (local.height - width * 2.0).max(1.0),
    );
    // 文字 / 选区 / 光标与控件四周至少留「圆角半径」的间隙（高 DPI 下按比例只多不少）。
    let padding = style.radius.max(0.0);
    let mut content = cloud_ui_core::Rect::new(
        inner.x + padding,
        inner.y + padding,
        (inner.width - padding * 2.0).max(1.0),
        (inner.height - padding * 2.0).max(1.0),
    );

    let editor = editor.borrow();
    let display = editor.display_text();
    // 只有真正按字形簇整形时才允许绘制连字；否则布局会与绘制不一致。
    let ligatures = style.ligature_enabled(multiline) && shaper.supports_shaping();
    let line_height = if multiline {
        style.size * 1.35
    } else {
        single_line_height(style, shaper)
    };
    // 行间距单位是物理像素，换成点再交给布局。
    let line_gap = style.line_spacing as f32 / scale.max(f32::EPSILON);
    let mut layout = cloud_ui_text::layout_shaped(
        &editor,
        LayoutStyle {
            width: content.width,
            wrap: multiline && style.auto_line_wrap,
            line_height,
            line_gap,
        },
        |text, layout_style| {
            shaper.shape(
                text,
                style.font,
                style.size,
                style.family.as_deref(),
                ligatures,
                layout_style,
            )
        },
    );
    // 横向溢出（关闭自动换行时）先给底部滚动条让出一条；再判断竖向溢出。
    let mut scrollable_h = false;
    if multiline && !style.auto_line_wrap && layout.content_width > content.width + 0.5 {
        scrollable_h = true;
        content.height = (content.height - SCROLLBAR_THICKNESS - SCROLLBAR_INSET).max(1.0);
    }
    // 竖向溢出时给滚动条让出右侧一条；重新排版（自动换行时宽度变窄，行数可能增加）。
    let mut scrollable = false;
    if multiline && layout.content_height > content.height + 0.5 {
        scrollable = true;
        content.width = (content.width - SCROLLBAR_THICKNESS - SCROLLBAR_INSET).max(1.0);
        layout = cloud_ui_text::layout_shaped(
            &editor,
            LayoutStyle {
                width: content.width,
                wrap: style.auto_line_wrap,
                line_height,
                line_gap,
            },
            |text, layout_style| {
                shaper.shape(
                    text,
                    style.font,
                    style.size,
                    style.family.as_deref(),
                    ligatures,
                    layout_style,
                )
            },
        );
    }
    let viewport_height = content.height;
    let viewport_width = content.width;
    let max_scroll = if multiline {
        (layout.content_height - viewport_height).max(0.0)
    } else {
        0.0
    };
    let max_scroll_x = (layout.content_width - viewport_width).max(0.0);
    geometry.scroll_max.set(max_scroll);
    geometry.scroll_max_x.set(max_scroll_x);
    let follow = geometry.follow_caret.replace(false);
    let mut scroll = geometry.scroll.get().clamp(0.0, max_scroll);
    let mut scroll_x = geometry.scroll_x.get().clamp(0.0, max_scroll_x);
    if follow {
        if multiline {
            let caret_top = layout.caret.y;
            let caret_bottom = caret_top + layout.caret.height;
            if caret_top < scroll {
                scroll = caret_top;
            } else if caret_bottom > scroll + viewport_height {
                scroll = caret_bottom - viewport_height;
            }
        }
        let caret_left = layout.caret.x;
        let caret_right = caret_left + 2.0;
        if caret_left < scroll_x {
            scroll_x = caret_left;
        } else if caret_right > scroll_x + viewport_width {
            scroll_x = caret_right - viewport_width;
        }
    }
    scroll = if multiline {
        scroll.clamp(0.0, max_scroll)
    } else {
        0.0
    };
    scroll_x = scroll_x.clamp(0.0, max_scroll_x);
    geometry.scroll.set(scroll);
    geometry.scroll_x.set(scroll_x);
    geometry.rect.set(rect);
    geometry.content.set(cloud_ui_core::Rect::new(
        rect.x + content.x - local.x,
        rect.y + content.y - local.y,
        content.width,
        content.height,
    ));
    geometry.scrollbar.set(cloud_ui_core::Rect::default());
    geometry.scroll_thumb.set(cloud_ui_core::Rect::default());
    geometry.scrollbar_h.set(cloud_ui_core::Rect::default());
    geometry.scroll_thumb_h.set(cloud_ui_core::Rect::default());
    *geometry.layout.borrow_mut() = Some(layout.clone());
    let top = if multiline {
        content.y
    } else {
        content.y + ((content.height - line_height) * 0.5).max(0.0)
    };
    let top_inner = top - content.y;
    let selection = editor.cursor().selection();
    let mut children = Vec::new();
    if editor.text().is_empty() && editor.preedit().is_none() && !style.placeholder.is_empty() {
        children.push(Element::Text {
            x: 0.0,
            y: top_inner,
            text: style.placeholder.clone(),
            size: style.size,
            slot: style.font,
            family: style.family.clone(),
            ligatures,
            color: Color::rgba(text_color.r, text_color.g, text_color.b, 128),
            italic: false,
        });
    }
    for rect in &layout.selection {
        children.push(Element::Rect {
            x: rect.x - scroll_x,
            y: top_inner + rect.y - scroll,
            width: rect.width,
            height: rect.height,
            radius: 0.0,
            color: selection_background,
        });
    }
    for line in &layout.lines {
        let text = &display[line.start..line.end];
        if text.is_empty() {
            continue;
        }
        // 整行一次绘制，由渲染器重新整形并逐字形上色；
        // 这样连字 / bidi 的视觉顺序不会被选区切分破坏。
        let mut spans = Vec::new();
        let selected_start = selection.start.max(line.start).min(line.end);
        let selected_end = selection.end.max(selected_start).min(line.end);
        if selected_end > selected_start {
            spans.push((
                selected_start - line.start..selected_end - line.start,
                selection_text,
            ));
        }
        children.push(Element::ShapedText {
            x: -scroll_x,
            y: top_inner + line.y - scroll,
            text: text.to_owned(),
            size: style.size,
            line_height,
            slot: style.font,
            family: style.family.clone(),
            ligatures,
            color: text_color,
            weight: 400,
            italic: false,
            underline: false,
            strike: false,
            spans,
        });
    }
    let mut caret_x = layout.caret.x;
    if let Some(preedit) = editor.preedit() {
        let y = top_inner + layout.caret.y - scroll;
        let width = shaper
            .measure(
                &preedit.text,
                style.font,
                style.size,
                style.family.as_deref(),
                ligatures,
            )
            .0;
        // RTL 组合串向左展开，光标留在右侧插入点。
        let rtl = layout.line_is_rtl(layout.caret.line);
        let x = if rtl { caret_x - width } else { caret_x };
        children.push(Element::ShapedText {
            x: x - scroll_x,
            y,
            text: preedit.text.clone(),
            size: style.size,
            line_height,
            slot: style.font,
            family: style.family.clone(),
            ligatures,
            color: text_color,
            weight: 400,
            italic: false,
            underline: false,
            strike: false,
            spans: Vec::new(),
        });
        children.push(Element::Line {
            from: (x - scroll_x, y + layout.caret.height - 1.5),
            to: (x - scroll_x + width, y + layout.caret.height - 1.5),
            thickness: 1.0,
            color: text_color,
        });
        if !rtl {
            caret_x += width;
        }
    }
    if focused && caret_visible {
        children.push(Element::Rect {
            x: caret_x - scroll_x,
            y: top_inner + layout.caret.y - scroll,
            width: 1.5,
            height: layout.caret.height,
            radius: 0.0,
            color: caret_color,
        });
    }
    let text_panel = cloud_ui_render::SelfDrawingPanel {
        x: content.x - local.x,
        y: content.y - local.y,
        width: content.width,
        height: content.height,
        clip: true,
        opacity: 255,
        draw: Vec::new(),
        children,
        regions: Vec::new(),
    };
    let mut outer_children = vec![Element::SelfDrawingPanel(text_panel)];
    if scrollable && max_scroll > 0.0 {
        let reserve = if scrollable_h {
            SCROLLBAR_THICKNESS + SCROLLBAR_INSET
        } else {
            0.0
        };
        let track = cloud_ui_core::Rect::new(
            local.x + local.width - SCROLLBAR_INSET - SCROLLBAR_THICKNESS,
            local.y + SCROLLBAR_INSET + style.radius.max(0.0),
            SCROLLBAR_THICKNESS,
            (scrollbar_max_length(local.height, style.radius) - reserve).max(1.0),
        );
        let thumb_height = (track.height * viewport_height / layout.content_height)
            .max(SCROLLBAR_THICKNESS * SCROLLBAR_MIN_THUMB_RATIO)
            .min(track.height);
        let travel = (track.height - thumb_height).max(0.0);
        let thumb_y = track.y + scroll / max_scroll * travel;
        let thumb = cloud_ui_core::Rect::new(track.x, thumb_y, track.width, thumb_height);
        outer_children.push(Element::Rect {
            x: track.x - local.x,
            y: track.y - local.y,
            width: track.width,
            height: track.height,
            radius: track.width * 0.5,
            color: SCROLLBAR_TRACK_COLOR,
        });
        outer_children.push(Element::Rect {
            x: thumb.x - local.x,
            y: thumb.y - local.y,
            width: thumb.width,
            height: thumb.height,
            radius: thumb.width * 0.5,
            color: SCROLLBAR_THUMB_COLOR,
        });
        geometry.scrollbar.set(cloud_ui_core::Rect::new(
            rect.x + track.x - local.x,
            rect.y + track.y - local.y,
            track.width,
            track.height,
        ));
        geometry.scroll_thumb.set(cloud_ui_core::Rect::new(
            rect.x + thumb.x - local.x,
            rect.y + thumb.y - local.y,
            thumb.width,
            thumb.height,
        ));
    }
    if scrollable_h && max_scroll_x > 0.0 {
        let reserve = if scrollable {
            SCROLLBAR_THICKNESS + SCROLLBAR_INSET
        } else {
            0.0
        };
        let track = cloud_ui_core::Rect::new(
            local.x + SCROLLBAR_INSET + style.radius.max(0.0),
            local.y + local.height - SCROLLBAR_INSET - SCROLLBAR_THICKNESS,
            (scrollbar_max_length(local.width, style.radius) - reserve).max(1.0),
            SCROLLBAR_THICKNESS,
        );
        let thumb_width = (track.width * viewport_width / layout.content_width)
            .max(SCROLLBAR_THICKNESS * SCROLLBAR_MIN_THUMB_RATIO)
            .min(track.width);
        let travel = (track.width - thumb_width).max(0.0);
        let thumb_x = track.x + scroll_x / max_scroll_x * travel;
        let thumb = cloud_ui_core::Rect::new(thumb_x, track.y, thumb_width, track.height);
        outer_children.push(Element::Rect {
            x: track.x - local.x,
            y: track.y - local.y,
            width: track.width,
            height: track.height,
            radius: track.height * 0.5,
            color: SCROLLBAR_TRACK_COLOR,
        });
        outer_children.push(Element::Rect {
            x: thumb.x - local.x,
            y: thumb.y - local.y,
            width: thumb.width,
            height: thumb.height,
            radius: thumb.height * 0.5,
            color: SCROLLBAR_THUMB_COLOR,
        });
        geometry.scrollbar_h.set(cloud_ui_core::Rect::new(
            rect.x + track.x - local.x,
            rect.y + track.y - local.y,
            track.width,
            track.height,
        ));
        geometry.scroll_thumb_h.set(cloud_ui_core::Rect::new(
            rect.x + thumb.x - local.x,
            rect.y + thumb.y - local.y,
            thumb.width,
            thumb.height,
        ));
    }
    // 整个编辑框画到一块离屏画布（双缓冲），再按 `opacity` 合成回窗口。
    let mut draw = Vec::new();
    if chrome {
        draw.push(Element::Rect {
            x: 0.0,
            y: 0.0,
            width: local.width,
            height: local.height,
            radius: style.radius,
            color: border,
        });
        draw.push(Element::Rect {
            x: inner.x - local.x,
            y: inner.y - local.y,
            width: inner.width,
            height: inner.height,
            radius: (style.radius - width).max(0.0),
            color: fill,
        });
    }
    elements.push(Element::SelfDrawingPanel(
        cloud_ui_render::SelfDrawingPanel {
            x: local.x,
            y: local.y,
            width: local.width,
            height: local.height,
            clip: true,
            opacity: style.opacity,
            draw,
            children: outer_children,
            regions: Vec::new(),
        },
    ));
}

impl super::View {
    /// 加一个自绘文本输入；编辑状态由调用方持有的 [`Editor`] 提供。
    ///
    /// `AppLayout` 负责焦点、键盘和鼠标；独立窗口可以用 [`crate::TextEditField`] 管理状态。
    #[allow(clippy::too_many_arguments)]
    pub fn self_drawn_text_edit(
        &mut self,
        name: impl Into<String>,
        editor: Rc<RefCell<Editor>>,
        geometry: Rc<TextGeometry>,
        style: TextEditStyle,
        focused: bool,
        caret_visible: bool,
        multiline: bool,
    ) -> cloud_ui_core::NodeId {
        let mut node = cloud_ui_core::Node::new(cloud_ui_core::NodeKind::Control);
        node.width = cloud_ui_core::SizeSpec::Auto;
        // 单行高度交给测量（字体行高 + 上下间隙）；多行沿用显式 `height`。
        node.height = if multiline {
            cloud_ui_core::SizeSpec::Fixed(style.height)
        } else {
            cloud_ui_core::SizeSpec::Auto
        };
        self.push(
            node,
            super::Widget::SelfDrawnTextEdit {
                name: name.into(),
                editor,
                geometry,
                style,
                multiline,
                focused,
                caret_visible,
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 外层是边框 / 滚动条，文字在第一个内嵌面板里。
    fn content_panel(
        panel: &cloud_ui_render::SelfDrawingPanel,
    ) -> &cloud_ui_render::SelfDrawingPanel {
        panel
            .children
            .iter()
            .find_map(|element| match element {
                cloud_ui_render::Element::SelfDrawingPanel(panel) => Some(panel),
                _ => None,
            })
            .expect("文字内容面板")
    }

    #[test]
    fn ligature_only_applies_to_plain_and_rich_single_line() {
        let with = |text_type| TextEditStyle {
            ligature: true,
            text_type,
            ..TextEditStyle::default()
        };
        assert!(with(TextType::PureText).ligature_enabled(false));
        assert!(with(TextType::RichText).ligature_enabled(false));
        assert!(!with(TextType::NumericText).ligature_enabled(false));
        assert!(!with(TextType::PasswordText).ligature_enabled(false));
        assert!(
            with(TextType::NumericText).ligature_enabled(true),
            "多行始终按开关生效"
        );
        assert!(!TextEditStyle::default().ligature_enabled(true), "缺省关闭");
    }

    #[test]
    fn single_line_height_follows_font_line_height_and_keeps_the_gap() {
        let style = TextEditStyle {
            size: 10.0,
            radius: 2.0,
            border_width: 1.0,
            height: 99.0,
            ..TextEditStyle::default()
        };
        let constraints = cloud_ui_core::Constraints {
            min_width: 0.0,
            max_width: 100.0,
            min_height: 0.0,
            max_height: 100.0,
        };
        let measure_text = |_: &str, _: FontSlot, size: f32| (size, size * 1.5);
        let mut shaper = crate::view::MeasureShaper::new(measure_text);
        let single = measure(&style, constraints, false, 1.0, &mut shaper);
        assert!(
            (single.height - (15.0 + (1.0 + 2.0) * 2.0)).abs() < 0.01,
            "单行高度 = 字体行高 + 上下边框/圆角间隙"
        );
        let multiline = measure(&style, constraints, true, 1.0, &mut shaper);
        assert!((multiline.height - 99.0).abs() < 0.01, "多行仍用显式高度");
        let fixed = TextEditStyle {
            single_line_height: Some(30.0),
            ..style
        };
        let single = measure(&fixed, constraints, false, 1.0, &mut shaper);
        assert!((single.height - 30.0).abs() < 0.01, "固定单行高度优先");
    }

    struct LigatureShaper;

    impl TextShaper for LigatureShaper {
        fn measure(
            &mut self,
            text: &str,
            _: FontSlot,
            size: f32,
            _: Option<&str>,
            _: bool,
        ) -> (f32, f32) {
            (text.chars().count() as f32 * size * 0.5, size * 1.25)
        }

        fn shape(
            &mut self,
            text: &str,
            _: FontSlot,
            _: f32,
            _: Option<&str>,
            _: bool,
            _: &LayoutStyle,
        ) -> cloud_ui_text::ShapedText {
            cloud_ui_text::ShapedText {
                lines: vec![cloud_ui_text::ShapedLine {
                    start: 0,
                    end: text.len(),
                    y: 0.0,
                    width: 20.0,
                    rtl: false,
                    glyphs: vec![cloud_ui_text::ShapedGlyph {
                        start: 0,
                        end: text.len(),
                        x: 0.0,
                        width: 20.0,
                        rtl: false,
                    }],
                }],
            }
        }

        fn supports_shaping(&self) -> bool {
            true
        }
    }

    #[test]
    fn self_drawn_text_edit_uses_shaped_clusters() {
        let mut view = crate::view::View::new(200.0, 40.0);
        let editor = Rc::new(RefCell::new(Editor::new("->")));
        editor.borrow_mut().set_cursor(cloud_ui_text::Cursor::at(1));
        let geometry = Rc::new(TextGeometry::default());
        view.self_drawn_text_edit(
            "input",
            Rc::clone(&editor),
            Rc::clone(&geometry),
            TextEditStyle::default(),
            true,
            true,
            false,
        );
        view.build_with_shaper(LigatureShaper);

        let layout = geometry.layout.borrow();
        let layout = layout.as_ref().expect("layout");
        assert_eq!(layout.clusters[0], vec![0, 2]);
        assert!((layout.caret_rect_at(1).expect("caret").x - 10.0).abs() < 0.01);
    }

    #[test]
    fn self_drawn_border_has_the_same_thickness_on_every_side() {
        let mut view = crate::view::View::new(200.0, 40.0);
        view.set_dpi(96);
        let editor = Rc::new(RefCell::new(Editor::new("hi")));
        let geometry = Rc::new(TextGeometry::default());
        let style = TextEditStyle {
            border_width: 1.0,
            radius: 6.0,
            ..TextEditStyle::default()
        };
        view.self_drawn_text_edit(
            "input",
            Rc::clone(&editor),
            geometry,
            style,
            false,
            false,
            false,
        );
        let document =
            view.build(|text, _slot, size| (text.chars().count() as f32 * size * 0.6, size * 1.25));
        let panel = document
            .elements
            .iter()
            .find_map(|element| match element {
                cloud_ui_render::Element::SelfDrawingPanel(panel) => Some(panel),
                _ => None,
            })
            .expect("自绘编辑框面板");
        let fill = panel
            .draw
            .iter()
            .find_map(|element| match element {
                cloud_ui_render::Element::Rect { x, y, width, .. } if *y > 0.0 => {
                    Some((*x, *width))
                }
                _ => None,
            })
            .expect("内部填充矩形");
        assert!((fill.0 - 1.0).abs() < f32::EPSILON, "左边框 1 点");
        assert!(
            (fill.1 - (panel.width - 2.0)).abs() < f32::EPSILON,
            "右边框也是 1 点"
        );
        let content = content_panel(panel);
        assert!(
            (content.x - panel.x - 7.0).abs() < f32::EPSILON,
            "文字区与边框之间留一个圆角半径（6 点）"
        );
        let text_x = content
            .children
            .iter()
            .find_map(|element| match element {
                cloud_ui_render::Element::ShapedText { x, .. } => Some(*x),
                _ => None,
            })
            .expect("正文元素");
        assert!(text_x.abs() < f32::EPSILON, "正文相对内容面板左上角");
    }

    #[test]
    fn self_drawn_border_is_fixed_physical_pixels_at_higher_dpi() {
        for (dpi, width, border_width, expected) in [
            (120, 203.0, 1.0, 1),
            (144, 200.0, 1.0, 1),
            (144, 203.0, 2.0, 2),
            (168, 200.0, 1.0, 1),
            (192, 201.0, 1.0, 1),
        ] {
            let scale = dpi as f32 / 96.0;
            let mut view = crate::view::View::new(width, 40.0);
            view.set_dpi(dpi);
            let editor = Rc::new(RefCell::new(Editor::new("hi")));
            let geometry = Rc::new(TextGeometry::default());
            let style = TextEditStyle {
                border_width,
                radius: 6.0,
                ..TextEditStyle::default()
            };
            view.self_drawn_text_edit(
                "input",
                Rc::clone(&editor),
                geometry,
                style,
                false,
                false,
                false,
            );
            let document = view
                .build(|text, _slot, size| (text.chars().count() as f32 * size * 0.6, size * 1.25));
            let panel = document
                .elements
                .iter()
                .find_map(|element| match element {
                    cloud_ui_render::Element::SelfDrawingPanel(panel) => Some(panel),
                    _ => None,
                })
                .expect("自绘编辑框面板");
            let fill = panel
                .draw
                .iter()
                .find_map(|element| match element {
                    cloud_ui_render::Element::Rect {
                        x,
                        y,
                        width,
                        height,
                        ..
                    } if *y > 0.0 => Some((*x, *y, *width, *height)),
                    _ => None,
                })
                .expect("内部填充矩形");
            // 按渲染器吸附后的设备像素算四边实际厚度：四边都应是固定物理像素。
            let outer_right = (panel.width * scale).round() as i32;
            let outer_bottom = (panel.height * scale).round() as i32;
            let inner_left = (fill.0 * scale).round() as i32;
            let inner_top = (fill.1 * scale).round() as i32;
            let inner_right = ((fill.0 + fill.2) * scale).round() as i32;
            let inner_bottom = ((fill.1 + fill.3) * scale).round() as i32;
            assert_eq!(inner_left, expected, "dpi={dpi} 左边框");
            assert_eq!(outer_right - inner_right, expected, "dpi={dpi} 右边框");
            assert_eq!(inner_top, expected, "dpi={dpi} 上边框");
            assert_eq!(outer_bottom - inner_bottom, expected, "dpi={dpi} 下边框");
        }
    }

    #[test]
    fn self_drawn_opacity_reaches_the_offscreen_panel() {
        let mut view = crate::view::View::new(200.0, 40.0);
        let editor = Rc::new(RefCell::new(Editor::new("hi")));
        let geometry = Rc::new(TextGeometry::default());
        let style = TextEditStyle {
            opacity: 128,
            ..TextEditStyle::default()
        };
        view.self_drawn_text_edit(
            "input",
            Rc::clone(&editor),
            geometry,
            style,
            false,
            false,
            false,
        );
        let document =
            view.build(|text, _slot, size| (text.chars().count() as f32 * size * 0.6, size * 1.25));
        let panel = document
            .elements
            .iter()
            .find_map(|element| match element {
                cloud_ui_render::Element::SelfDrawingPanel(panel) => Some(panel),
                _ => None,
            })
            .expect("自绘编辑框面板");
        assert_eq!(panel.opacity, 128);
        assert!(panel.clip, "编辑框走离屏画布（双缓冲）");
    }

    #[test]
    fn selected_text_uses_the_selection_text_color() {
        let mut view = crate::view::View::new(200.0, 40.0);
        let editor = Rc::new(RefCell::new(Editor::new("abc")));
        editor
            .borrow_mut()
            .set_cursor(cloud_ui_text::Cursor::span(1, 2));
        let geometry = Rc::new(TextGeometry::default());
        let style = TextEditStyle {
            text_color: Some(Color::rgb(10, 20, 30)),
            selection_color: Some(Color::rgb(200, 210, 220)),
            ..TextEditStyle::default()
        };
        view.self_drawn_text_edit(
            "input",
            Rc::clone(&editor),
            geometry,
            style,
            true,
            true,
            false,
        );
        let document =
            view.build(|text, _slot, size| (text.chars().count() as f32 * size * 0.6, size * 1.25));
        let panel = document
            .elements
            .iter()
            .find_map(|element| match element {
                cloud_ui_render::Element::SelfDrawingPanel(panel) => Some(panel),
                _ => None,
            })
            .expect("自绘编辑框面板");
        let content = content_panel(panel);
        let color_at = |offset: usize| {
            content.children.iter().find_map(|element| match element {
                cloud_ui_render::Element::ShapedText {
                    text, color, spans, ..
                } if text == "abc" => Some(
                    spans
                        .iter()
                        .find(|(range, _)| range.contains(&offset))
                        .map_or(*color, |(_, color)| *color),
                ),
                _ => None,
            })
        };
        assert_eq!(color_at(0), Some(Color::rgb(10, 20, 30)));
        assert_eq!(color_at(1), Some(Color::rgb(200, 210, 220)));
        assert_eq!(color_at(2), Some(Color::rgb(10, 20, 30)));
    }

    #[test]
    fn line_spacing_is_a_physical_pixel_gap() {
        let mut view = crate::view::View::new(200.0, 120.0);
        // 150% DPI：6 物理像素 = 4 点。
        view.set_dpi(144);
        let editor = Rc::new(RefCell::new(Editor::new("a\nb")));
        let geometry = Rc::new(TextGeometry::default());
        let style = TextEditStyle {
            line_spacing: 6,
            ..TextEditStyle::default()
        };
        view.self_drawn_text_edit(
            "input",
            Rc::clone(&editor),
            geometry,
            style,
            false,
            false,
            true,
        );
        let document =
            view.build(|text, _slot, size| (text.chars().count() as f32 * size * 0.6, size * 1.25));
        let panel = document
            .elements
            .iter()
            .find_map(|element| match element {
                cloud_ui_render::Element::SelfDrawingPanel(panel) => Some(panel),
                _ => None,
            })
            .expect("自绘编辑框面板");
        let content = content_panel(panel);
        let ys: Vec<f32> = content
            .children
            .iter()
            .filter_map(|element| match element {
                cloud_ui_render::Element::ShapedText { y, text, .. } if !text.is_empty() => {
                    Some(*y)
                }
                _ => None,
            })
            .collect();
        assert_eq!(ys.len(), 2, "两行文本");
        let line_height = 14.0 * 1.35;
        assert!(
            (ys[1] - ys[0] - (line_height + 4.0)).abs() < 0.01,
            "行步长 = 行高 + 6 物理像素（150% DPI 下 4 点）"
        );
    }

    #[test]
    fn multiline_scrolls_to_caret_and_registers_scroll_target() {
        let mut view = crate::view::View::new(200.0, 120.0);
        let text = "0\n1\n2\n3\n4\n5\n6\n7";
        let mut editor = Editor::new(text);
        editor.set_cursor(cloud_ui_text::Cursor::at(text.len()));
        let editor = Rc::new(RefCell::new(editor));
        let geometry = Rc::new(TextGeometry::default());
        geometry.follow_caret.set(true);
        let style = TextEditStyle {
            height: 70.0,
            line_spacing: 0,
            ..TextEditStyle::default()
        };
        view.self_drawn_text_edit(
            "input",
            Rc::clone(&editor),
            Rc::clone(&geometry),
            style,
            true,
            true,
            true,
        );
        let document =
            view.build(|text, _slot, size| (text.chars().count() as f32 * size * 0.6, size * 1.25));
        assert!(geometry.scroll_max.get() > 0.0);
        let scroll = geometry.scroll.get();
        assert!(scroll > 0.0, "光标在末尾时应滚到底");
        let target = document
            .scroll_targets
            .iter()
            .find(|target| target.name == "input" && target.axis == ScrollAxis::Vertical)
            .expect("多行编辑框应登记竖向滚动");
        assert!((target.handle.get() - scroll).abs() < 0.01);
        assert!(target.thumb.3 > 0.0);

        // 用户手动滚到顶部后，下一次排版不能把光标强行拉回可见区。
        geometry.scroll.set(0.0);
        geometry.follow_caret.set(false);
        let _ =
            view.build(|text, _slot, size| (text.chars().count() as f32 * size * 0.6, size * 1.25));
        assert_eq!(geometry.scroll.get(), 0.0);

        // 键盘 / 输入把 follow 打开后，才重新跟随光标。
        geometry.follow_caret.set(true);
        let _ =
            view.build(|text, _slot, size| (text.chars().count() as f32 * size * 0.6, size * 1.25));
        assert!(geometry.scroll.get() > 0.0);
    }

    #[test]
    fn multiline_without_wrap_scrolls_horizontally() {
        let mut view = crate::view::View::new(200.0, 120.0);
        let text = "abcdefghijklmnopqrstuvwxyz0123456789";
        let mut editor = Editor::new(text);
        editor.set_cursor(cloud_ui_text::Cursor::at(text.len()));
        let editor = Rc::new(RefCell::new(editor));
        let geometry = Rc::new(TextGeometry::default());
        geometry.follow_caret.set(true);
        let style = TextEditStyle {
            height: 70.0,
            auto_line_wrap: false,
            line_spacing: 0,
            ..TextEditStyle::default()
        };
        view.self_drawn_text_edit(
            "input",
            Rc::clone(&editor),
            Rc::clone(&geometry),
            style,
            true,
            true,
            true,
        );
        let document =
            view.build(|text, _slot, size| (text.chars().count() as f32 * size * 0.6, size * 1.25));
        assert!(geometry.scroll_max_x.get() > 0.0);
        let scroll_x = geometry.scroll_x.get();
        assert!(scroll_x > 0.0, "光标在行尾时应横向滚到末尾");
        let target = document
            .scroll_targets
            .iter()
            .find(|target| target.name == "input" && target.axis == ScrollAxis::Horizontal)
            .expect("关闭自动换行时应登记横向滚动");
        assert!((target.handle.get() - scroll_x).abs() < 0.01);
    }

    #[test]
    fn single_line_scrolls_horizontally_to_caret() {
        let mut view = crate::view::View::new(200.0, 60.0);
        let text = "abcdefghijklmnopqrstuvwxyz0123456789";
        let mut editor = Editor::new(text);
        editor.set_cursor(cloud_ui_text::Cursor::at(text.len()));
        let editor = Rc::new(RefCell::new(editor));
        let geometry = Rc::new(TextGeometry::default());
        geometry.follow_caret.set(true);
        let style = TextEditStyle {
            height: 34.0,
            ..TextEditStyle::default()
        };
        view.self_drawn_text_edit(
            "input",
            Rc::clone(&editor),
            Rc::clone(&geometry),
            style,
            true,
            true,
            false,
        );
        let _ =
            view.build(|text, _slot, size| (text.chars().count() as f32 * size * 0.6, size * 1.25));
        assert!(geometry.scroll_max_x.get() > 0.0);
        assert!(
            geometry.scroll_x.get() > 0.0,
            "单行文本光标在末尾时应横向滚动"
        );
    }

    #[test]
    fn self_drawn_text_edit_emits_text_and_caret() {
        let mut view = crate::view::View::new(200.0, 40.0);
        let editor = Rc::new(RefCell::new(Editor::new("hi")));
        let geometry = Rc::new(TextGeometry::default());
        view.self_drawn_text_edit(
            "input",
            Rc::clone(&editor),
            geometry,
            TextEditStyle::default(),
            true,
            true,
            false,
        );
        let document =
            view.build(|text, _slot, size| (text.chars().count() as f32 * size * 0.6, size * 1.25));
        assert!(document.regions.iter().any(|region| region.name == "input"));
        let panel = document
            .elements
            .iter()
            .find_map(|element| match element {
                cloud_ui_render::Element::SelfDrawingPanel(panel) => Some(panel),
                _ => None,
            })
            .expect("自绘内容面板");
        let content = content_panel(panel);
        assert!(content.children.iter().any(|element| matches!(
            element,
            cloud_ui_render::Element::ShapedText { text, .. } if text == "hi"
        )));
        assert!(content.children.iter().any(|element| matches!(
            element,
            cloud_ui_render::Element::Rect { width, .. } if (*width - 1.5).abs() < f32::EPSILON
        )));
    }
}
