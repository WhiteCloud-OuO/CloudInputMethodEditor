//! ActivePanel 的窗口内浮层外观：标题栏、收缩胶囊、表面命中区域与内容裁剪。
//!
//! 交互状态（拖动 / 缩放 / 收缩）由 `AppLayout` 持有；这里只负责按给定矩形画出来。

use cloud_ui_core::{Edges, NodeId, Rect};

use cloud_ui_render::{Color, Element, FontSlot, PathCommand};

use super::{
    ScrollablePageState, ScrollablePageStyle, SelfDrawingPanelContext, SelfDrawingPanelStyle,
    SelfDrawingPanelText, Theme, View, ring_path, squircle_path,
};

/// 展开状态的标题栏高度（点）。
pub const HEADER_HEIGHT: f32 = 32.0;
/// 收缩胶囊的缺省尺寸与视觉圆角。
pub const COLLAPSED_WIDTH: f32 = 64.0;
pub const COLLAPSED_HEIGHT: f32 = 28.0;
pub const COLLAPSED_RADIUS: f32 = 12.0;
/// 展开状态的标题栏按钮边长（收缩）。
pub const COLLAPSE_BUTTON: f32 = 24.0;
/// 四边 / 四角缩放命中区。
pub const RESIZE_BORDER: f32 = 6.0;
pub const RESIZE_CORNER: f32 = 10.0;
/// 拖动阈值：小于它按点击处理。
pub const DRAG_THRESHOLD: f32 = 3.0;

/// ActivePanel 的外观参数。
#[derive(Debug, Clone)]
pub struct ActivePanelStyle {
    pub title: String,
    pub background: Color,
    pub header_background: Color,
    pub title_color: Color,
    pub muted: Color,
    pub border: Color,
    pub radius: f32,
}

impl ActivePanelStyle {
    /// 从主题派生一套缺省外观。
    pub fn from_theme(theme: &Theme, title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            background: theme.surface,
            header_background: theme.surface_alt,
            title_color: theme.text,
            muted: theme.muted,
            border: theme.border,
            radius: 10.0,
        }
    }
}

impl View {
    /// 画一个 ActivePanel；`content` 只在展开状态调用。
    ///
    /// 调用方负责把返回的节点放到覆盖层里；这里按 `rect` 设置绝对位置 / 尺寸。
    #[allow(clippy::too_many_arguments)]
    pub fn active_panel(
        &mut self,
        name: impl Into<String>,
        style: ActivePanelStyle,
        rect: Rect,
        collapsed: bool,
        scroll: ScrollablePageState,
        content_opacity: f32,
        content: impl FnOnce(&mut Self),
    ) -> NodeId {
        let name = name.into();
        let panel = self.panel_count;
        self.panel_count += 1;
        if collapsed {
            let draw_name = name.clone();
            let draw_style = style.clone();
            let capsule = self.self_drawing_panel(
                format!("{name}/__capsule"),
                SelfDrawingPanelStyle::default(),
                move |panel| draw_capsule(panel, &draw_style, &draw_name),
            );
            self.set_width(capsule, COLLAPSED_WIDTH);
            self.set_height(capsule, COLLAPSED_HEIGHT);
            self.set_position_absolute(capsule, rect.x, rect.y);
            return capsule;
        }

        let surface_name = format!("{name}/__surface");
        let header_name = format!("{name}/__header");
        let border_name = format!("{name}/__border");
        let content_name = format!("{name}/__content");
        let header_style = style.clone();
        let border_style = style.clone();
        let content_height = (rect.height - HEADER_HEIGHT).max(1.0);
        let scroll_style = ScrollablePageStyle {
            height: content_height,
            client_gap: 0.0,
            padding: Edges::default(),
            gap: 0.0,
            background: None,
            radius: 0.0,
            scrollbar: true,
            scrollbar_width: 6.0,
            ..ScrollablePageStyle::default()
        };
        let root = self.container(
            cloud_ui_core::NodeKind::SubpageContainer,
            cloud_ui_core::LayoutSpec::Flex {
                direction: cloud_ui_core::Axis::Column,
                wrap: false,
                justify: cloud_ui_core::Justify::Start,
                align: cloud_ui_core::Align::Start,
                gap: 0.0,
            },
            Edges::default(),
            super::Widget::Panel {
                style: super::PanelStyle {
                    background: style.background,
                    radius: style.radius,
                    padding: Edges::default(),
                    ..super::PanelStyle::default()
                },
            },
            move |ui| {
                let surface = ui.hit_surface(surface_name);
                ui.set_position_absolute(surface, 0.0, 0.0);

                let header = ui.self_drawing_panel(
                    header_name,
                    SelfDrawingPanelStyle::default(),
                    move |panel| draw_header(panel, &header_style),
                );
                ui.set_width_percent(header, 1.0);
                ui.set_height(header, HEADER_HEIGHT);

                let content = ui.clip_container(
                    Some(panel),
                    (content_opacity.clamp(0.0, 1.0) * 255.0).round() as u8,
                    move |ui| {
                        ui.scrollable_page(content_name, scroll_style, scroll, |ui| content(ui));
                    },
                );
                ui.set_width_percent(content, 1.0);
                ui.set_height(content, content_height);

                // 边框最后画，盖住标题栏与内容的最外沿，和胶囊用同一套圆角 / 颜色。
                let border = ui.self_drawing_panel(
                    border_name,
                    SelfDrawingPanelStyle::default(),
                    move |panel| draw_border(panel, &border_style),
                );
                ui.set_position_absolute(border, 0.0, 0.0);
                ui.set_width_percent(border, 1.0);
                ui.set_height_percent(border, 1.0);
            },
        );
        self.set_width(root, rect.width);
        self.set_height(root, rect.height);
        self.set_position_absolute(root, rect.x, rect.y);
        root
    }
}

fn draw_header(panel: &mut SelfDrawingPanelContext<'_>, style: &ActivePanelStyle) {
    let width = panel.width();
    let height = panel.height();
    panel.rect(
        Rect::new(0.0, 0.0, width, height),
        style.radius,
        style.header_background,
    );
    // 标题栏下沿保持直角，否则圆角会在内容区顶部露出背景色。
    panel.rect(
        Rect::new(0.0, height * 0.5, width, height * 0.5),
        0.0,
        style.header_background,
    );
    let button = COLLAPSE_BUTTON.min(height);
    let right = width - 8.0;
    let collapse_left = (right - button).max(0.0);
    draw_minus(
        panel,
        (collapse_left + button * 0.5, height * 0.5),
        style.muted,
    );
    let title = truncate(panel, &style.title, (collapse_left - 24.0).max(8.0), 13.0);
    let text = SelfDrawingPanelText::new(13.0, style.title_color);
    let (_, text_height) = panel.measure(&title, text.slot, text.size);
    panel.text(title, 12.0, (height - text_height).max(0.0) * 0.5, text);
}

fn draw_capsule(panel: &mut SelfDrawingPanelContext<'_>, style: &ActivePanelStyle, name: &str) {
    let width = panel.width();
    let height = panel.height();
    push_squircle(
        panel,
        0.0,
        0.0,
        width,
        height,
        COLLAPSED_RADIUS,
        style.border,
    );
    push_squircle(
        panel,
        1.0,
        1.0,
        (width - 2.0).max(0.0),
        (height - 2.0).max(0.0),
        (COLLAPSED_RADIUS - 1.0).max(0.0),
        style.header_background,
    );

    let arrow = 10.0;
    let arrow_x = width - arrow - 5.0;
    draw_plus(panel, (arrow_x + arrow * 0.5, height * 0.5), style.muted);
    let title = truncate(panel, &style.title, (arrow_x - 12.0).max(4.0), 12.0);
    let text = SelfDrawingPanelText::new(12.0, style.title_color);
    let (_, text_height) = panel.measure(&title, text.slot, text.size);
    panel.text(title, 6.0, (height - text_height).max(0.0) * 0.5, text);
    panel.region(
        format!("{name}/__surface"),
        Rect::new(0.0, 0.0, width, height),
    );
}

fn push_squircle(
    panel: &mut SelfDrawingPanelContext<'_>,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    radius: f32,
    color: Color,
) {
    if width <= 0.0 || height <= 0.0 {
        return;
    }
    let commands: Vec<PathCommand> = squircle_path(x, y, width, height, radius);
    panel.push(Element::Path { commands, color });
}

/// 展开面板的整圈边框：外圈顺时针、内圈逆时针，非零填充下得到一圈线。
fn draw_border(panel: &mut SelfDrawingPanelContext<'_>, style: &ActivePanelStyle) {
    let width = panel.width();
    let height = panel.height();
    if width <= 2.0 || height <= 2.0 {
        return;
    }
    let commands = ring_path(
        0.0,
        0.0,
        width,
        height,
        style.radius,
        super::border_points(1.0, panel.scale()),
    );
    panel.push(Element::Path {
        commands,
        color: style.border,
    });
}

/// 展开状态的收缩按钮：一条横线。
fn draw_minus(panel: &mut SelfDrawingPanelContext<'_>, center: (f32, f32), color: Color) {
    let half = 3.5;
    panel.line(
        (center.0 - half, center.1),
        (center.0 + half, center.1),
        1.2 / panel.scale(),
        color,
    );
}

/// 收缩胶囊的展开按钮：一个加号。
fn draw_plus(panel: &mut SelfDrawingPanelContext<'_>, center: (f32, f32), color: Color) {
    let half = 3.5;
    let thickness = 1.2 / panel.scale();
    panel.line(
        (center.0 - half, center.1),
        (center.0 + half, center.1),
        thickness,
        color,
    );
    panel.line(
        (center.0, center.1 - half),
        (center.0, center.1 + half),
        thickness,
        color,
    );
}

/// 按可用宽度截断标题并补 `…`。
fn truncate(
    panel: &mut SelfDrawingPanelContext<'_>,
    text: &str,
    max_width: f32,
    size: f32,
) -> String {
    let slot = FontSlot::Candidate;
    if panel.measure(text, slot, size).0 <= max_width {
        return text.to_owned();
    }
    let mut result = String::new();
    for ch in text.chars() {
        let mut candidate = result.clone();
        candidate.push(ch);
        candidate.push('…');
        if panel.measure(&candidate, slot, size).0 > max_width {
            break;
        }
        result.push(ch);
    }
    result.push('…');
    result
}

#[cfg(test)]
mod tests {
    use super::super::reverse_path;
    use super::*;

    fn signed_area(commands: &[PathCommand]) -> f32 {
        let mut points = Vec::new();
        for command in commands {
            if let PathCommand::MoveTo(x, y) | PathCommand::LineTo(x, y) = command {
                points.push((*x, *y));
            }
        }
        let mut area = 0.0;
        for index in 0..points.len() {
            let (x1, y1) = points[index];
            let (x2, y2) = points[(index + 1) % points.len()];
            area += x1 * y2 - x2 * y1;
        }
        area * 0.5
    }

    #[test]
    fn reversed_inner_path_has_opposite_winding() {
        let outer = squircle_path(0.0, 0.0, 200.0, 100.0, 10.0);
        let inner = reverse_path(squircle_path(1.0, 1.0, 198.0, 98.0, 9.0));
        let outer_area = signed_area(&outer);
        let inner_area = signed_area(&inner);
        assert!(outer_area > 0.0, "外圈应顺时针");
        assert!(
            outer_area * inner_area < 0.0,
            "内圈必须反向，非零填充才会挖出边框内孔"
        );
    }
}
