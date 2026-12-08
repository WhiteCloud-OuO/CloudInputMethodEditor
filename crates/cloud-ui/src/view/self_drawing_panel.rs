//! 自绘面板控件：应用按布局后的实际尺寸直接生成渲染元素与命中区域。
//!
//! `View::self_drawing_panel(name, style, |panel| …)` 的闭包在每次 `build` 时调用，拿到的是
//! 面板的**局部坐标**（左上角为原点）；所有元素先画到一块裁剪面板里，命中区域由
//! `View` 在展开时平移到文档坐标。适合日历、预览图这类布局简单但绘制自由的控件。
//!
//! ```ignore
//! view.self_drawing_panel("preview", SelfDrawingPanelStyle::filled(theme.surface, 8.0), move |panel| {
//!     panel.rect(Rect::new(8.0, 8.0, 64.0, 32.0), 4.0, theme.accent);
//!     panel.text_centered("预览", Rect::new(8.0, 8.0, 64.0, 32.0), text);
//!     panel.region("preview/click", Rect::new(8.0, 8.0, 64.0, 32.0));
//! });
//! ```

use std::rc::Rc;

use cloud_ui_core::Rect;
use cloud_ui_render::{Color, Element, FontSlot, HitRect, HitShape, Region};

/// 存进 `View` 控件的绘制闭包；`Rc` 让 `Widget` 保持可克隆。
#[derive(Clone)]
pub(super) struct SelfDrawingPanelDraw(Rc<dyn Fn(&mut SelfDrawingPanelContext<'_>)>);

impl SelfDrawingPanelDraw {
    /// 包一个绘制闭包。
    pub(super) fn new(draw: impl Fn(&mut SelfDrawingPanelContext<'_>) + 'static) -> Self {
        Self(Rc::new(draw))
    }

    /// 按面板实际尺寸调用一次。
    pub(super) fn call(&self, panel: &mut SelfDrawingPanelContext<'_>) {
        (self.0)(panel);
    }
}

impl std::fmt::Debug for SelfDrawingPanelDraw {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SelfDrawingPanelDraw")
    }
}

/// 自绘面板样式。
#[derive(Debug, Clone, Copy)]
pub struct SelfDrawingPanelStyle {
    /// 底板颜色；`None` = 透明。
    pub background: Option<Color>,

    /// 底板圆角（点）。
    pub radius: f32,
}

impl Default for SelfDrawingPanelStyle {
    fn default() -> Self {
        Self {
            background: None,
            radius: 0.0,
        }
    }
}

impl SelfDrawingPanelStyle {
    /// 带底色的面板。
    pub fn filled(background: Color, radius: f32) -> Self {
        Self {
            background: Some(background),
            radius: radius.max(0.0),
        }
    }
}

/// 自绘面板里的文字样式。
#[derive(Debug, Clone, Copy)]
pub struct SelfDrawingPanelText {
    pub size: f32,
    pub slot: FontSlot,
    pub color: Color,
}

impl SelfDrawingPanelText {
    /// 用候选字体槽建一个文字样式。
    pub fn new(size: f32, color: Color) -> Self {
        Self {
            size,
            slot: FontSlot::Candidate,
            color,
        }
    }
}

/// 自绘面板里的富文本样式：可指定字族、字重、斜体、下划线、删除线。
#[derive(Debug, Clone)]
pub struct SelfDrawingPanelStyledText {
    pub size: f32,
    pub family: Option<String>,
    pub color: Color,
    pub weight: u16,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub gamma: f32,
}

impl SelfDrawingPanelStyledText {
    /// 用指定字号 / 颜色建一份常规字重样式。
    pub fn new(size: f32, color: Color) -> Self {
        Self {
            size,
            family: None,
            color,
            weight: 400,
            italic: false,
            underline: false,
            strike: false,
            gamma: 1.0,
        }
    }
}

/// 一次 `View::self_drawing_panel` 绘制拿到的上下文；坐标都相对面板左上角。
pub struct SelfDrawingPanelContext<'a> {
    name: &'a str,
    width: f32,
    height: f32,
    pointer: Option<(f32, f32)>,
    scale: f32,
    elements: &'a mut Vec<Element>,
    regions: &'a mut Vec<Region>,
    measure: &'a mut dyn FnMut(&str, FontSlot, f32) -> (f32, f32),
}

impl<'a> SelfDrawingPanelContext<'a> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        name: &'a str,
        width: f32,
        height: f32,
        pointer: Option<(f32, f32)>,
        scale: f32,
        elements: &'a mut Vec<Element>,
        regions: &'a mut Vec<Region>,
        measure: &'a mut dyn FnMut(&str, FontSlot, f32) -> (f32, f32),
    ) -> Self {
        Self {
            name,
            width,
            height,
            pointer,
            scale,
            elements,
            regions,
            measure,
        }
    }

    /// 面板名（`View::self_drawing_panel` 的第一个参数）。
    pub fn name(&self) -> &str {
        self.name
    }

    /// 面板宽度（点）。
    pub fn width(&self) -> f32 {
        self.width
    }

    /// 面板高度（点）。
    pub fn height(&self) -> f32 {
        self.height
    }

    /// 指针在面板里的位置（点）；不在面板上时为 `None`。
    pub fn pointer(&self) -> Option<(f32, f32)> {
        self.pointer
    }

    /// 当前窗口的 DPI 缩放（96 = 1.0）；画 1 物理像素线时用它换算。
    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// 量一段文字的宽高（点）。
    pub fn measure(&mut self, text: &str, slot: FontSlot, size: f32) -> (f32, f32) {
        (self.measure)(text, slot, size)
    }

    /// 追加任意渲染元素（坐标按面板局部坐标解释）。
    pub fn push(&mut self, element: Element) {
        self.elements.push(element);
    }

    /// 矩形 / 圆角矩形。
    pub fn rect(&mut self, rect: Rect, radius: f32, color: Color) {
        self.elements.push(Element::Rect {
            x: rect.x,
            y: rect.y,
            width: rect.width,
            height: rect.height,
            radius: radius.max(0.0),
            color,
        });
    }

    /// 线段。
    pub fn line(&mut self, from: (f32, f32), to: (f32, f32), thickness: f32, color: Color) {
        self.elements.push(Element::Line {
            from,
            to,
            thickness,
            color,
        });
    }

    /// 圆。
    pub fn circle(&mut self, cx: f32, cy: f32, radius: f32, color: Color) {
        self.elements.push(Element::Circle {
            cx,
            cy,
            radius: radius.max(0.0),
            color,
        });
    }

    /// 以 `(x, y)` 为文字行框左上角画一段文字。
    pub fn text(&mut self, text: impl Into<String>, x: f32, y: f32, style: SelfDrawingPanelText) {
        self.elements.push(Element::Text {
            x,
            y,
            text: text.into(),
            size: style.size,
            slot: style.slot,
            family: None,
            ligatures: true,
            color: style.color,
            italic: false,
        });
    }

    /// 按指定字族 / 字重 / 斜体 / 下划线 / 删除线画一段文字。
    pub fn styled_text(
        &mut self,
        text: impl Into<String>,
        x: f32,
        y: f32,
        style: SelfDrawingPanelStyledText,
    ) {
        self.elements.push(Element::StyledText {
            x,
            y,
            text: text.into(),
            size: style.size,
            line_height: style.size * 1.25,
            family: style.family,
            color: style.color,
            italic: style.italic,
            strike: style.strike,
            underline: style.underline,
            weight: style.weight,
            gamma: style.gamma,
        });
    }

    /// 在矩形里水平、垂直居中画一段文字。
    pub fn text_centered(
        &mut self,
        text: impl Into<String>,
        rect: Rect,
        style: SelfDrawingPanelText,
    ) {
        let text = text.into();
        let (width, height) = self.measure(&text, style.slot, style.size);
        self.text(
            text,
            rect.x + (rect.width - width).max(0.0) * 0.5,
            rect.y + (rect.height - height).max(0.0) * 0.5,
            style,
        );
    }

    /// 登记一块矩形命中区域；名字在窗口内唯一。
    pub fn region(&mut self, name: impl Into<String>, rect: Rect) {
        self.region_shape(
            name,
            HitShape::Rect(HitRect::new(rect.x, rect.y, rect.width, rect.height)),
        );
    }

    /// 登记任意形状的命中区域（圆角、圆、路径等）。
    pub fn region_shape(&mut self, name: impl Into<String>, shape: HitShape) {
        self.regions.push(Region::new(name, shape, false));
    }

    /// 指针是否落在矩形里。
    pub fn contains(&self, rect: Rect) -> bool {
        let Some((x, y)) = self.pointer else {
            return false;
        };
        x >= rect.x && x < rect.right() && y >= rect.y && y < rect.bottom()
    }
}
