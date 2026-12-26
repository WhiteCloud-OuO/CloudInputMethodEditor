//! 篮子控件的外观与绘制：圆角矩形底色 + 实线 / 虚线圆角边框 + 居中提示文字。
//!
//! 文件占用、读写与事件在 [`crate::basket`] 和 `app_layout` 里；这里只负责这一帧画出什么。

use std::cell::Cell;
use std::rc::Rc;

use cloud_ui_core::Rect;
use cloud_ui_render::{CONTROL_RADIUS, Color, Element, FontSlot};

use super::{TextShaper, Theme, ring_path, snap_local};

/// 篮子提示文字的字体样式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BasketFontStyle {
    /// 常规。
    #[default]
    Normal,

    /// 粗体。
    Bold,

    /// 斜体。
    Italic,

    /// 粗斜体。
    BoldItalic,
}

impl BasketFontStyle {
    /// 解析 `normal` / `bold` / `italic` / `bold_italic`（也认空格 / 连字符写法）。
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "normal" | "regular" => Some(Self::Normal),
            "bold" => Some(Self::Bold),
            "italic" => Some(Self::Italic),
            "bold_italic" | "bold italic" | "bold-italic" | "bolditalic" => Some(Self::BoldItalic),
            _ => None,
        }
    }

    fn weight(self) -> u16 {
        match self {
            Self::Bold | Self::BoldItalic => 700,
            Self::Normal | Self::Italic => 400,
        }
    }

    fn italic(self) -> bool {
        matches!(self, Self::Italic | Self::BoldItalic)
    }
}

/// 篮子提示文字的字体属性：字族、字号、字型。
#[derive(Debug, Clone, PartialEq)]
pub struct BasketFont {
    /// 字族名；`None` 用候选文字槽的默认字族。
    pub name: Option<String>,

    /// 字号（点）。
    pub size: f32,

    /// 字型。
    pub style: BasketFontStyle,
}

impl Default for BasketFont {
    fn default() -> Self {
        Self {
            name: None,
            size: 14.0,
            style: BasketFontStyle::Normal,
        }
    }
}

/// 篮子控件样式。
#[derive(Debug, Clone)]
pub struct BasketStyle {
    /// 圆角矩形区域填充色。
    pub fill_color: Color,

    /// 圆角矩形边框颜色。
    pub border_color: Color,

    /// 边框线宽（物理像素，正数至少 1px，不随 DPI 缩放）；`0` 不画边框。
    pub border_width: f32,

    /// 边框是不是虚线（`- - - -`）。
    pub border_dash: bool,

    /// 提示文字。
    pub text: String,

    /// 提示文字颜色。
    pub text_color: Color,

    /// 提示文字字体属性。
    pub text_font: BasketFont,

    /// 圆角半径（点）。
    pub radius: f32,

    /// 是否启用（`max_capacity == 0` 时禁用，整体转灰半透明）。
    pub enabled: bool,
}

impl Default for BasketStyle {
    fn default() -> Self {
        Self {
            fill_color: Color::rgb(255, 255, 255),
            border_color: Color::rgb(208, 208, 213),
            border_width: 1.0,
            border_dash: true,
            text: String::new(),
            text_color: Color::rgb(110, 110, 118),
            text_font: BasketFont::default(),
            radius: CONTROL_RADIUS,
            enabled: true,
        }
    }
}

impl BasketStyle {
    /// 从主题取缺省外观（底色 `surface`、边框 `border`、文字 `muted`）。
    pub fn from_theme(theme: &Theme) -> Self {
        Self {
            fill_color: theme.surface,
            border_color: theme.border,
            text_color: theme.muted,
            ..Self::default()
        }
    }
}

/// 在布局结果里画一个篮子，并把它的窗口矩形写进 `geometry`（拖放命中用）。
#[allow(clippy::too_many_arguments)]
pub(crate) fn add_basket(
    elements: &mut Vec<Element>,
    local: Rect,
    drawn: (f32, f32),
    style: &BasketStyle,
    geometry: &Rc<Cell<Rect>>,
    scale: f32,
    shaper: &mut dyn TextShaper,
) {
    let scale = if scale > 0.0 { scale } else { 1.0 };
    // 与面板 / 复选框一致：边缘按绝对位置吸附到设备像素，避免直边落在半个像素上发虚。
    let left = snap_local(local.x, drawn.0, scale);
    let top = snap_local(local.y, drawn.1, scale);
    let right = snap_local(local.x + local.width, drawn.0, scale);
    let bottom = snap_local(local.y + local.height, drawn.1, scale);
    let local = Rect::new(left, top, (right - left).max(0.0), (bottom - top).max(0.0));
    let screen = Rect::new(
        drawn.0 + local.x,
        drawn.1 + local.y,
        local.width,
        local.height,
    );
    geometry.set(screen);

    let (fill, border, text_color) = if style.enabled {
        (style.fill_color, style.border_color, style.text_color)
    } else {
        (
            super::disabled_color(style.fill_color),
            super::disabled_color(style.border_color),
            super::disabled_color(style.text_color),
        )
    };
    if fill.a > 0 && local.width > 0.0 && local.height > 0.0 {
        elements.push(Element::Rect {
            x: local.x,
            y: local.y,
            width: local.width,
            height: local.height,
            radius: style.radius.max(0.0),
            color: fill,
        });
    }
    let border_width = style.border_width.max(0.0);
    if border_width > 0.0 && border.a > 0 && local.width > 0.0 && local.height > 0.0 {
        let thickness = super::border_points(border_width, scale);
        if style.border_dash {
            add_dashed_rounded_border(elements, local, style.radius, thickness, border, scale);
        } else {
            let commands = ring_path(
                local.x,
                local.y,
                local.width,
                local.height,
                style.radius,
                thickness,
            );
            if !commands.is_empty() {
                elements.push(Element::Path {
                    commands,
                    color: border,
                });
            }
        }
    }

    if !style.text.is_empty() {
        let family = style.text_font.name.as_deref();
        let (text_width, _) = shaper.measure(
            &style.text,
            FontSlot::Candidate,
            style.text_font.size,
            family,
            true,
        );
        let line_height = style.text_font.size * 1.25;
        let x = local.x + (local.width - text_width).max(0.0) * 0.5;
        let y = local.y + (local.height - line_height).max(0.0) * 0.5;
        elements.push(Element::StyledText {
            x,
            y,
            text: style.text.clone(),
            size: style.text_font.size,
            line_height,
            family: style.text_font.name.clone(),
            color: text_color,
            italic: style.text_font.style.italic(),
            strike: false,
            underline: false,
            weight: style.text_font.style.weight(),
            gamma: 1.0,
        });
    }
}

/// 沿圆角矩形周长按「6 物理像素实线 + 4 物理像素空白」画虚线。
fn add_dashed_rounded_border(
    elements: &mut Vec<Element>,
    rect: Rect,
    radius: f32,
    thickness: f32,
    color: Color,
    scale: f32,
) {
    let half = thickness * 0.5;
    let left = rect.x + half;
    let top = rect.y + half;
    let width = (rect.width - thickness).max(0.0);
    let height = (rect.height - thickness).max(0.0);
    if width <= 0.0 || height <= 0.0 {
        return;
    }
    let radius = radius.max(0.0).min(width.min(height) * 0.5);
    let points = rounded_rect_outline(left, top, width, height, radius);
    if points.len() < 2 {
        return;
    }
    let mut cumulative = Vec::with_capacity(points.len());
    let mut total = 0.0f32;
    cumulative.push(0.0f32);
    for pair in points.windows(2) {
        total += (pair[1].0 - pair[0].0).hypot(pair[1].1 - pair[0].1);
        cumulative.push(total);
    }
    total +=
        (points[0].0 - points[points.len() - 1].0).hypot(points[0].1 - points[points.len() - 1].1);
    if total <= f32::EPSILON {
        return;
    }
    let dash = 6.0 / scale;
    let gap = 4.0 / scale;
    let point_at = |distance: f32| -> (f32, f32) {
        let distance = distance.clamp(0.0, total);
        if distance <= 0.0 {
            return points[0];
        }
        if distance >= total {
            return points[0];
        }
        for index in 0..points.len() - 1 {
            let start = cumulative[index];
            let end = cumulative[index + 1];
            if distance <= end {
                let segment = (end - start).max(f32::EPSILON);
                let t = (distance - start) / segment;
                let (x1, y1) = points[index];
                let (x2, y2) = points[index + 1];
                return (x1 + (x2 - x1) * t, y1 + (y2 - y1) * t);
            }
        }
        let start = cumulative[points.len() - 1];
        let segment = (total - start).max(f32::EPSILON);
        let t = ((distance - start) / segment).clamp(0.0, 1.0);
        let (x1, y1) = points[points.len() - 1];
        let (x2, y2) = points[0];
        (x1 + (x2 - x1) * t, y1 + (y2 - y1) * t)
    };
    let mut start = 0.0f32;
    while start < total {
        let end = (start + dash).min(total);
        // 跨折点的虚线拆成多段，避免在圆角处走直线抄近路。
        let mut cursor = start;
        while cursor < end - f32::EPSILON {
            let mut next = end;
            for &distance in cumulative.iter().skip(1).chain(std::iter::once(&total)) {
                if distance > cursor + f32::EPSILON {
                    next = distance.min(end);
                    break;
                }
            }
            let from = point_at(cursor);
            let to = point_at(next);
            if from != to {
                elements.push(Element::Line {
                    from,
                    to,
                    thickness,
                    color,
                });
            }
            cursor = next;
            if next >= end - f32::EPSILON {
                break;
            }
        }
        start += dash + gap;
    }
}

/// 闭合圆角矩形的周长折线（首尾不重复，调用方按环绕处理最后一段）。
fn rounded_rect_outline(x: f32, y: f32, width: f32, height: f32, radius: f32) -> Vec<(f32, f32)> {
    let r = radius.min(width * 0.5).min(height * 0.5).max(0.0);
    if r <= f32::EPSILON {
        return vec![
            (x, y),
            (x + width, y),
            (x + width, y + height),
            (x, y + height),
        ];
    }
    const ARC_SEGMENTS: usize = 6;
    let mut points = Vec::with_capacity(ARC_SEGMENTS * 4 + 4);
    let mut push = |point: (f32, f32)| {
        if points
            .last()
            .is_none_or(|last: &(f32, f32)| (last.0 - point.0).hypot(last.1 - point.1) > 1e-4)
        {
            points.push(point);
        }
    };
    // 从左上角圆弧的右端点开始顺时针走一圈。
    push((x + r, y));
    push((x + width - r, y));
    let arc = |cx: f32, cy: f32, start: f32, end: f32, push: &mut dyn FnMut((f32, f32))| {
        for step in 1..=ARC_SEGMENTS {
            let t = step as f32 / ARC_SEGMENTS as f32;
            let angle = start + (end - start) * t;
            push((cx + angle.cos() * r, cy + angle.sin() * r));
        }
    };
    let half_pi = std::f32::consts::FRAC_PI_2;
    arc(x + width - r, y + r, -half_pi, 0.0, &mut push);
    push((x + width, y + height - r));
    arc(x + width - r, y + height - r, 0.0, half_pi, &mut push);
    push((x + r, y + height));
    arc(
        x + r,
        y + height - r,
        half_pi,
        std::f32::consts::PI,
        &mut push,
    );
    push((x, y + r));
    arc(
        x + r,
        y + r,
        std::f32::consts::PI,
        std::f32::consts::PI + half_pi,
        &mut push,
    );
    points
}
