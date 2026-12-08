//! 单行 / 多行文本编辑框：`View` 里的外观参数与自绘绘制。
//!
//! 自绘文本宿主（脚本窗口 / 独立窗口）用 [`add_self_drawn_content`] 只画文字层：
//! 控件背景 / 边框 / 内部滚动条仍由文档里的 `Element::TextEdit` / `Element::TextBox` 画。
//! 对话框没有这两类元素，用 [`add_self_drawn`] 连背景 / 边框 / 滚动条一起画。

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use cloud_ui_core::Rect;
use cloud_ui_render::{
    Color, Element, FontSlot, SCROLLBAR_INSET, SCROLLBAR_MIN_THUMB_RATIO, SCROLLBAR_THICKNESS,
    SCROLLBAR_THUMB_COLOR, SCROLLBAR_TRACK_COLOR, ScrollAxis, ScrollHandle, ScrollTarget, SvgAlign,
    TextBox as TextBoxElement, TextBoxScroll, TextEdit as TextEditElement, scrollbar_max_length,
};
use cloud_ui_text::{Editor, LayoutStyle, TextLayout};

use super::TextShaper;

/// 文本编辑框的绘制参数（点）。
#[derive(Debug, Clone)]
pub struct TextEditStyle {
    pub height: f32,
    pub radius: f32,

    /// 内部填充；`None` = 透明。
    pub fill: Option<Color>,

    /// 边框颜色；`None` = 渲染器缺省边框色。
    pub border: Option<Color>,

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

    /// 覆盖 `font` 槽位解析出的字族；`None` = 跟随槽位 / 主题。
    pub family: Option<String>,

    /// 是否启用标准 / 上下文连字（`liga` / `clig` / `calt`）。
    ///
    /// 目前只有对话框 / `SelfDrawnTextHost` 路径生效；`View::text_edit` / `text_box` 的
    /// `Element::TextEdit` / `TextBox` 不携带这个字段。
    pub ligature: bool,

    /// 字体样式位：1 加粗 / 2 斜体 / 4 下划线 / 8 删除线，对应 Lua 的 `font_flag`。
    pub font_flag: u8,

    /// 空文本时显示的提示文字；空串 = 不显示。
    ///
    /// 只对对话框 / 自绘宿主生效。
    pub placeholder: String,

    /// 多行编辑框的行间额外间距（**物理像素**）；`0` = 不额外留空。
    pub line_spacing: u16,

    /// 整个编辑框（边框 / 背景 / 文字 / 光标）的不透明度；`255` = 不透明。
    ///
    /// 只对对话框 / 自绘宿主生效；`View` 元素由渲染器自己画。
    pub opacity: u8,

    pub read_only: bool,

    /// 只允许数字、最左侧负号与最多一个小数点；只对单行 `text_edit` 生效。
    ///
    /// 打开后不建 TSF / 输入法上下文；粘贴与程序赋值会先 trim，整段不合法时保持原文本。
    pub numeric_mode: bool,

    /// 自动换行；多行编辑框设为 `false` 时内容超宽会出现底部水平滚动条。
    pub auto_line_wrap: bool,
}

impl Default for TextEditStyle {
    fn default() -> Self {
        Self {
            height: 34.0,
            radius: 8.0,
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
            font_flag: 0,
            placeholder: String::new(),
            line_spacing: 0,
            opacity: 255,
            read_only: false,
            numeric_mode: false,
            auto_line_wrap: true,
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
}

pub(crate) fn measure(
    style: &TextEditStyle,
    constraints: cloud_ui_core::Constraints,
) -> cloud_ui_core::Size {
    cloud_ui_core::Size::new(
        constraints.max_width,
        style.height.min(constraints.max_height),
    )
}

pub fn build(
    elements: &mut Vec<Element>,
    rect: cloud_ui_core::Rect,
    name: &str,
    text: &str,
    style: &TextEditStyle,
) {
    elements.push(Element::TextEdit(TextEditElement {
        x: rect.x,
        y: rect.y,
        width: rect.width,
        height: rect.height,
        radius: style.radius,
        fill: style.fill,
        border: style.border,
        border_width: style.border_width,
        border_width_fixed: true,
        svg: None,
        svg_size: (0.0, 0.0),
        svg_align: SvgAlign::Left,
        svg_tint: None,
        selection_background: style.selection_background,
        selection_color: style.selection_color,
        caret_color: style.caret_color,
        text_color: style.text_color,
        read_only: style.read_only,
        numeric_mode: style.numeric_mode,
        deselect_on_blur: true,
        passkey: false,
        font_name: style.family.clone(),
        font_flag: style.font_flag,
        handlers: Vec::new(),
        text: text.to_owned(),
        font: style.font,
        size: Some(style.size),
        region_name: name.to_owned(),
    }));
}

pub(crate) fn build_box(
    elements: &mut Vec<Element>,
    rect: cloud_ui_core::Rect,
    name: &str,
    text: &str,
    style: &TextEditStyle,
) {
    elements.push(Element::TextBox(TextBoxElement {
        x: rect.x,
        y: rect.y,
        width: rect.width,
        height: rect.height,
        radius: style.radius,
        fill: style.fill,
        border: style.border,
        border_width: style.border_width,
        border_width_fixed: true,
        content_gap: 2.0,
        selection_background: style.selection_background,
        selection_color: style.selection_color,
        caret_color: style.caret_color,
        text_color: style.text_color,
        read_only: style.read_only,
        deselect_on_blur: true,
        auto_line_wrap: style.auto_line_wrap,
        line_spacing: style.line_spacing,
        font_name: style.family.clone(),
        font_flag: style.font_flag,
        handlers: Vec::new(),
        text: text.to_owned(),
        font: style.font,
        size: Some(style.size),
        region_name: name.to_owned(),
        h_scroll: TextBoxScroll::default(),
        v_scroll: TextBoxScroll::default(),
    }));
}

/// 自绘编辑框在窗口里的几何与最近一次布局，供对话框做点击命中与滚动。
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
    /// 最近几次排版缓存（`key` = 文本 / 光标 / 宽度 / 样式指纹）。
    ///
    /// 光标闪烁、悬停这类只改绘制不改文本的重画直接复用，避免反复整形长文本。
    pub(crate) layout_cache: RefCell<Vec<(u64, TextLayout)>>,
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
            layout_cache: RefCell::new(Vec::new()),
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

/// 排版缓存键：文本版本 / 光标 / 宽度 / 换行 / 字体与行距都要参与。
fn layout_cache_key(
    editor: &Editor,
    style: &TextEditStyle,
    multiline: bool,
    width: f32,
    wrap: bool,
    line_height: f32,
    line_gap: f32,
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    editor.revision().hash(&mut hasher);
    let cursor = editor.cursor();
    cursor.anchor.hash(&mut hasher);
    cursor.caret.hash(&mut hasher);
    editor.is_password().hash(&mut hasher);
    width.to_bits().hash(&mut hasher);
    wrap.hash(&mut hasher);
    multiline.hash(&mut hasher);
    style.size.to_bits().hash(&mut hasher);
    style.line_spacing.hash(&mut hasher);
    style.ligature.hash(&mut hasher);
    style.font_flag.hash(&mut hasher);
    line_height.to_bits().hash(&mut hasher);
    line_gap.to_bits().hash(&mut hasher);
    style.family.as_deref().hash(&mut hasher);
    font_slot_index(style.font).hash(&mut hasher);
    hasher.finish()
}

fn font_slot_index(slot: FontSlot) -> u8 {
    match slot {
        FontSlot::Candidate => 0,
        FontSlot::Pinyin => 1,
        FontSlot::ItemNumber => 2,
        FontSlot::Translate => 3,
    }
}

fn cached_layout(geometry: &TextGeometry, key: u64) -> Option<TextLayout> {
    geometry
        .layout_cache
        .borrow()
        .iter()
        .rev()
        .find(|(cached, _)| *cached == key)
        .map(|(_, layout)| layout.clone())
}

fn remember_layout(geometry: &TextGeometry, key: u64, layout: &TextLayout) {
    let mut cache = geometry.layout_cache.borrow_mut();
    if let Some((_, cached)) = cache.iter_mut().find(|(cached, _)| *cached == key) {
        *cached = layout.clone();
        return;
    }
    cache.push((key, layout.clone()));
    if cache.len() > 4 {
        cache.remove(0);
    }
}

/// 把自绘编辑框写进元素列表：背景 / 边框 / 选区 / 文字 / 光标 / 滚动条全部是文档元素。
#[allow(clippy::too_many_arguments)]
pub fn add_self_drawn(
    elements: &mut Vec<Element>,
    rect: Rect,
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
        editor,
        geometry,
        style,
        multiline,
        focused,
        caret_visible,
        scale,
        shaper,
        true,
        true,
    );
}

/// 只画文字 / 选区 / 光标（背景、边框、滚动条由调用方画）。
///
/// 脚本窗口 / 独立窗口的 `text_edit` / `text_box` 宿主用这一份：控件背景与
/// 内部滚动条已经由文档元素画好，宿主窗口只负责文字层。
#[allow(clippy::too_many_arguments)]
pub fn add_self_drawn_content(
    elements: &mut Vec<Element>,
    rect: Rect,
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
        editor,
        geometry,
        style,
        multiline,
        focused,
        caret_visible,
        scale,
        shaper,
        false,
        false,
    );
}

#[allow(clippy::too_many_arguments)]
fn add_self_drawn_impl(
    elements: &mut Vec<Element>,
    rect: Rect,
    editor: &Rc<RefCell<Editor>>,
    geometry: &TextGeometry,
    style: &TextEditStyle,
    multiline: bool,
    focused: bool,
    caret_visible: bool,
    scale: f32,
    shaper: &mut dyn TextShaper,
    chrome: bool,
    scrollbars: bool,
) {
    let border = style.border.unwrap_or(Color::rgb(62, 62, 72));
    let fill = style.fill.unwrap_or(Color::rgb(24, 24, 30));
    let text_color = style.text_color.unwrap_or(Color::rgb(230, 230, 235));
    let selection_background = style
        .selection_background
        .unwrap_or(Color::rgba(80, 120, 220, 140));
    let selection_text = style.selection_color.unwrap_or(Color::rgb(255, 255, 255));
    let caret_color = style.caret_color.unwrap_or(text_color);
    let local = rect;
    let width = style.border_width.max(0.0).min(local.width * 0.5);
    let inner = Rect::new(
        local.x + width,
        local.y + width,
        (local.width - width * 2.0).max(1.0),
        (local.height - width * 2.0).max(1.0),
    );
    // 文字 / 选区 / 光标与控件四周至少留「圆角半径」的间隙。
    let padding = style.radius.max(0.0);
    let mut content = Rect::new(
        inner.x + padding,
        inner.y + padding,
        (inner.width - padding * 2.0).max(1.0),
        (inner.height - padding * 2.0).max(1.0),
    );

    let editor = editor.borrow();
    let display = editor.display_text();
    let ligatures = style.ligature && shaper.supports_shaping();
    let line_height = if multiline {
        style.size * 1.35
    } else {
        single_line_height(style, shaper)
    };
    // 行间距单位是物理像素，换成点再交给布局。
    let line_gap = style.line_spacing as f32 / scale.max(f32::EPSILON);
    let weight = if style.font_flag & 1 != 0 { 700 } else { 400 };
    let italic = style.font_flag & 2 != 0;
    let underline = style.font_flag & 4 != 0;
    let strike = style.font_flag & 8 != 0;
    let mut build_layout = |width: f32, wrap: bool| {
        let key = layout_cache_key(
            &editor,
            style,
            multiline,
            width,
            wrap,
            line_height,
            line_gap,
        );
        if let Some(layout) = cached_layout(geometry, key) {
            return layout;
        }
        let layout = cloud_ui_text::layout_shaped(
            &editor,
            LayoutStyle {
                width,
                wrap,
                line_height,
                line_gap,
            },
            |text, layout_style| {
                shaper.shape_styled(
                    text,
                    style.font,
                    style.size,
                    style.family.as_deref(),
                    ligatures,
                    weight,
                    italic,
                    layout_style,
                )
            },
        );
        remember_layout(geometry, key, &layout);
        layout
    };
    let mut layout = build_layout(content.width, multiline && style.auto_line_wrap);
    // 横向溢出（关闭自动换行时）先给底部滚动条让出一条；再判断竖向溢出。
    let mut scrollable_h = false;
    if scrollbars
        && multiline
        && !style.auto_line_wrap
        && layout.content_width > content.width + 0.5
    {
        scrollable_h = true;
        content.height = (content.height - SCROLLBAR_THICKNESS - SCROLLBAR_INSET).max(1.0);
    }
    // 竖向溢出时给滚动条让出右侧一条；重新排版（自动换行时宽度变窄，行数可能增加）。
    let mut scrollable = false;
    if scrollbars && multiline && layout.content_height > content.height + 0.5 {
        scrollable = true;
        content.width = (content.width - SCROLLBAR_THICKNESS - SCROLLBAR_INSET).max(1.0);
        layout = build_layout(content.width, style.auto_line_wrap);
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
    geometry.content.set(Rect::new(
        rect.x + content.x - local.x,
        rect.y + content.y - local.y,
        content.width,
        content.height,
    ));
    geometry.scrollbar.set(Rect::default());
    geometry.scroll_thumb.set(Rect::default());
    geometry.scrollbar_h.set(Rect::default());
    geometry.scroll_thumb_h.set(Rect::default());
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
            italic,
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
            weight,
            italic,
            underline,
            strike,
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
            weight,
            italic,
            underline,
            strike,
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
        opacity: style.opacity,
        draw: Vec::new(),
        children,
        regions: Vec::new(),
    };
    let mut outer_children = vec![Element::SelfDrawingPanel(text_panel)];
    if scrollbars && scrollable && max_scroll > 0.0 {
        let reserve = if scrollable_h {
            SCROLLBAR_THICKNESS + SCROLLBAR_INSET
        } else {
            0.0
        };
        let track = Rect::new(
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
        let thumb = Rect::new(track.x, thumb_y, track.width, thumb_height);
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
        geometry.scrollbar.set(Rect::new(
            rect.x + track.x - local.x,
            rect.y + track.y - local.y,
            track.width,
            track.height,
        ));
        geometry.scroll_thumb.set(Rect::new(
            rect.x + thumb.x - local.x,
            rect.y + thumb.y - local.y,
            thumb.width,
            thumb.height,
        ));
    }
    if scrollbars && scrollable_h && max_scroll_x > 0.0 {
        let reserve = if scrollable {
            SCROLLBAR_THICKNESS + SCROLLBAR_INSET
        } else {
            0.0
        };
        let track = Rect::new(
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
        let thumb = Rect::new(thumb_x, track.y, thumb_width, track.height);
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
        geometry.scrollbar_h.set(Rect::new(
            rect.x + track.x - local.x,
            rect.y + track.y - local.y,
            track.width,
            track.height,
        ));
        geometry.scroll_thumb_h.set(Rect::new(
            rect.x + thumb.x - local.x,
            rect.y + thumb.y - local.y,
            thumb.width,
            thumb.height,
        ));
    }
    // 整个编辑框画到一块离屏画布（双缓冲），再按 `opacity` 合成回窗口。
    let draw = if chrome {
        vec![
            Element::Rect {
                x: 0.0,
                y: 0.0,
                width: local.width,
                height: local.height,
                radius: style.radius,
                color: border,
            },
            Element::Rect {
                x: inner.x - local.x,
                y: inner.y - local.y,
                width: inner.width,
                height: inner.height,
                radius: (style.radius - width).max(0.0),
                color: fill,
            },
        ]
    } else {
        Vec::new()
    };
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

/// 把多行编辑框的滚动条登记给对话框壳（拖滑块 / 滚轮都走 `ScrollTarget`）。
pub fn push_scroll_target(
    targets: &mut Vec<ScrollTarget>,
    name: &str,
    rect: Rect,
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

impl super::View {
    /// 加一个单行文本编辑框；输入结果通过 `AppEvent::TextChanged { name, .. }` 交回。
    ///
    /// `text` 是当前文本（应用状态）；宿主会按它同步，用户输入后应用先更新状态再重建视图。
    pub fn text_edit(
        &mut self,
        name: impl Into<String>,
        text: impl Into<String>,
        style: TextEditStyle,
    ) -> cloud_ui_core::NodeId {
        let mut node = cloud_ui_core::Node::new(cloud_ui_core::NodeKind::Control);
        node.width = cloud_ui_core::SizeSpec::Auto;
        node.height = cloud_ui_core::SizeSpec::Fixed(style.height);
        self.push(
            node,
            super::Widget::TextEdit {
                name: name.into(),
                text: text.into(),
                style,
            },
        )
    }

    /// 加一个多行文本编辑框（自动换行、内部滚动条由宿主查询后回写）。
    pub fn text_box(
        &mut self,
        name: impl Into<String>,
        text: impl Into<String>,
        style: TextEditStyle,
    ) -> cloud_ui_core::NodeId {
        let mut node = cloud_ui_core::Node::new(cloud_ui_core::NodeKind::Control);
        node.width = cloud_ui_core::SizeSpec::Auto;
        node.height = cloud_ui_core::SizeSpec::Fixed(style.height);
        self.push(
            node,
            super::Widget::TextBox {
                name: name.into(),
                text: text.into(),
                style,
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeric_mode_reaches_the_text_edit_element() {
        let mut view = crate::view::View::new(200.0, 40.0);
        let style = TextEditStyle {
            numeric_mode: true,
            ..TextEditStyle::default()
        };
        view.text_edit("number", "12", style);
        let document =
            view.build(|text, _slot, size| (text.chars().count() as f32 * size * 0.6, size * 1.25));
        let edit = document
            .elements
            .iter()
            .find_map(|element| match element {
                cloud_ui_render::Element::TextEdit(edit) => Some(edit),
                _ => None,
            })
            .expect("text edit");
        assert!(edit.numeric_mode);
    }

    fn measure(text: &str, _slot: FontSlot, size: f32) -> (f32, f32) {
        (text.chars().count() as f32 * size * 0.6, size * 1.25)
    }

    fn content_panel(
        panel: &cloud_ui_render::SelfDrawingPanel,
    ) -> &cloud_ui_render::SelfDrawingPanel {
        panel
            .children
            .iter()
            .find_map(|element| match element {
                Element::SelfDrawingPanel(panel) => Some(panel),
                _ => None,
            })
            .expect("文字内容面板")
    }

    #[test]
    fn self_drawn_text_emits_text_selection_and_caret() {
        let editor = Rc::new(RefCell::new(Editor::new("hello")));
        editor
            .borrow_mut()
            .set_cursor(cloud_ui_text::Cursor::span(1, 4));
        let geometry = TextGeometry::default();
        let style = TextEditStyle {
            selection_background: Some(Color::rgb(10, 20, 30)),
            ..TextEditStyle::default()
        };
        let mut shaper = super::super::MeasureShaper::new(measure);
        let mut elements = Vec::new();
        add_self_drawn(
            &mut elements,
            Rect::new(0.0, 0.0, 200.0, 40.0),
            &editor,
            &geometry,
            &style,
            false,
            true,
            true,
            1.0,
            &mut shaper,
        );
        let panel = elements
            .iter()
            .find_map(|element| match element {
                Element::SelfDrawingPanel(panel) => Some(panel),
                _ => None,
            })
            .expect("自绘编辑框面板");
        let content = content_panel(panel);
        assert!(content.children.iter().any(|element| matches!(
            element,
            Element::ShapedText { text, .. } if text == "hello"
        )));
        assert!(content.children.iter().any(|element| matches!(
            element,
            Element::Rect { color, .. } if *color == Color::rgb(10, 20, 30)
        )));
        assert!(content.children.iter().any(|element| matches!(
            element,
            Element::Rect { width, .. } if (*width - 1.5).abs() < f32::EPSILON
        )));
    }

    #[test]
    fn self_drawn_border_is_uniform_on_every_side() {
        let editor = Rc::new(RefCell::new(Editor::new("hi")));
        let geometry = TextGeometry::default();
        let style = TextEditStyle {
            border_width: 1.0,
            radius: 6.0,
            ..TextEditStyle::default()
        };
        let mut shaper = super::super::MeasureShaper::new(measure);
        let mut elements = Vec::new();
        add_self_drawn(
            &mut elements,
            Rect::new(0.0, 0.0, 200.0, 40.0),
            &editor,
            &geometry,
            &style,
            false,
            false,
            false,
            1.0,
            &mut shaper,
        );
        let panel = elements
            .iter()
            .find_map(|element| match element {
                Element::SelfDrawingPanel(panel) => Some(panel),
                _ => None,
            })
            .expect("自绘编辑框面板");
        let fill = panel
            .draw
            .iter()
            .find_map(|element| match element {
                Element::Rect { x, y, width, .. } if *y > 0.0 => Some((*x, *width)),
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
    }

    #[test]
    fn multiline_follows_caret_and_registers_scroll_target() {
        let text = "0\n1\n2\n3\n4\n5\n6\n7";
        let mut editor = Editor::new(text);
        editor.set_cursor(cloud_ui_text::Cursor::at(text.len()));
        let editor = Rc::new(RefCell::new(editor));
        let geometry = TextGeometry::default();
        geometry.follow_caret.set(true);
        let style = TextEditStyle {
            height: 70.0,
            ..TextEditStyle::default()
        };
        let rect = Rect::new(0.0, 0.0, 200.0, 70.0);
        let mut shaper = super::super::MeasureShaper::new(measure);
        let mut elements = Vec::new();
        add_self_drawn(
            &mut elements,
            rect,
            &editor,
            &geometry,
            &style,
            true,
            true,
            true,
            1.0,
            &mut shaper,
        );
        assert!(geometry.scroll_max.get() > 0.0);
        assert!(geometry.scroll.get() > 0.0, "光标在末尾时应滚到底");
        let mut targets = Vec::new();
        push_scroll_target(&mut targets, "input", rect, &geometry, true);
        let target = targets
            .iter()
            .find(|target| target.name == "input" && target.axis == ScrollAxis::Vertical)
            .expect("多行编辑框应登记竖向滚动");
        assert!((target.handle.get() - geometry.scroll.get()).abs() < 0.01);
        assert!(target.thumb.3 > 0.0);

        // 用户手动滚到顶部后，下一次排版不能把光标强行拉回可见区。
        geometry.scroll.set(0.0);
        geometry.follow_caret.set(false);
        let mut elements = Vec::new();
        add_self_drawn(
            &mut elements,
            rect,
            &editor,
            &geometry,
            &style,
            true,
            true,
            true,
            1.0,
            &mut shaper,
        );
        assert_eq!(geometry.scroll.get(), 0.0);
    }

    #[test]
    fn font_flag_reaches_shaped_text_style() {
        let editor = Rc::new(RefCell::new(Editor::new("ab")));
        let geometry = TextGeometry::default();
        let style = TextEditStyle {
            font_flag: 0b1111,
            border_width: 0.0,
            radius: 0.0,
            ..TextEditStyle::default()
        };
        let mut shaper = super::super::MeasureShaper::new(measure);
        let mut elements = Vec::new();
        add_self_drawn_content(
            &mut elements,
            Rect::new(0.0, 0.0, 200.0, 40.0),
            &editor,
            &geometry,
            &style,
            false,
            true,
            true,
            1.0,
            &mut shaper,
        );
        let panel = elements
            .iter()
            .find_map(|element| match element {
                Element::SelfDrawingPanel(panel) => Some(panel),
                _ => None,
            })
            .expect("自绘内容面板");
        let content = content_panel(panel);
        let shaped = content
            .children
            .iter()
            .find_map(|element| match element {
                Element::ShapedText {
                    text,
                    weight,
                    italic,
                    underline,
                    strike,
                    ..
                } if text == "ab" => Some((*weight, *italic, *underline, *strike)),
                _ => None,
            })
            .expect("正文 ShapedText");
        assert_eq!(shaped, (700, true, true, true));
    }

    #[test]
    fn layout_cache_avoids_reshaping_until_text_or_cursor_changes() {
        struct CountingShaper {
            calls: std::rc::Rc<Cell<usize>>,
        }
        impl TextShaper for CountingShaper {
            fn measure(
                &mut self,
                text: &str,
                _slot: FontSlot,
                size: f32,
                _family: Option<&str>,
                _ligatures: bool,
            ) -> (f32, f32) {
                (text.chars().count() as f32 * size * 0.6, size * 1.25)
            }

            fn shape(
                &mut self,
                text: &str,
                _slot: FontSlot,
                size: f32,
                _family: Option<&str>,
                _ligatures: bool,
                style: &cloud_ui_text::LayoutStyle,
            ) -> cloud_ui_text::ShapedText {
                self.calls.set(self.calls.get() + 1);
                let mut measure = |text: &str| text.chars().count() as f32 * size * 0.6;
                cloud_ui_text::grapheme_shape(text, style, &mut measure)
            }
        }

        let calls = std::rc::Rc::new(Cell::new(0));
        let mut shaper = CountingShaper {
            calls: std::rc::Rc::clone(&calls),
        };
        let editor = Rc::new(RefCell::new(Editor::new("hello world")));
        let geometry = TextGeometry::default();
        let style = TextEditStyle {
            border_width: 0.0,
            radius: 0.0,
            ..TextEditStyle::default()
        };
        let mut elements = Vec::new();
        let mut draw = |editor: &Rc<RefCell<Editor>>, elements: &mut Vec<Element>| {
            add_self_drawn_content(
                elements,
                Rect::new(0.0, 0.0, 200.0, 40.0),
                editor,
                &geometry,
                &style,
                false,
                true,
                true,
                1.0,
                &mut shaper,
            );
        };
        draw(&editor, &mut elements);
        let first = calls.get();
        assert!(first > 0, "第一次要真正整形");
        draw(&editor, &mut elements);
        assert_eq!(calls.get(), first, "光标闪烁不应重新整形");

        editor.borrow_mut().set_cursor(cloud_ui_text::Cursor::at(1));
        draw(&editor, &mut elements);
        assert!(calls.get() > first, "光标变了要重新排版");
    }

    #[test]
    fn content_only_skips_chrome_and_scrollbars() {
        let text = "0\n1\n2\n3\n4\n5\n6\n7";
        let editor = Rc::new(RefCell::new(Editor::new(text)));
        let geometry = TextGeometry::default();
        let style = TextEditStyle {
            height: 40.0,
            border_width: 0.0,
            radius: 0.0,
            ..TextEditStyle::default()
        };
        let mut shaper = super::super::MeasureShaper::new(measure);
        let mut elements = Vec::new();
        add_self_drawn_content(
            &mut elements,
            Rect::new(0.0, 0.0, 120.0, 40.0),
            &editor,
            &geometry,
            &style,
            true,
            true,
            true,
            1.0,
            &mut shaper,
        );
        let panel = elements
            .iter()
            .find_map(|element| match element {
                Element::SelfDrawingPanel(panel) => Some(panel),
                _ => None,
            })
            .expect("自绘内容面板");
        assert!(panel.draw.is_empty(), "内容模式不画背景 / 边框");
        assert_eq!(panel.children.len(), 1, "内容模式不画内部滚动条");
        assert!(geometry.scroll_max.get() > 0.0, "滚动范围仍要算出来");
        assert_eq!(
            geometry.content.get().width,
            120.0,
            "宿主窗口本身就是文本视口，不能再扣滚动条宽度"
        );
    }

    #[test]
    fn geometry_clamps_points_outside_the_content() {
        let geometry = TextGeometry::default();
        geometry.content.set(Rect::new(10.0, 10.0, 100.0, 20.0));
        assert_eq!(
            geometry.clamped_content_position((-50.0, -50.0)),
            Some((0.0, 0.0))
        );
        assert_eq!(
            geometry.clamped_content_position((200.0, 200.0)),
            Some((100.0, 20.0))
        );
        assert!(geometry.content_position((5.0, 5.0)).is_none());
    }
}
