//! 按钮滑轨：一组文字按钮 + 一个选中滑块。
//!
//! 绘制顺序：外层圆角边框 → 内部填充 → 选中滑块 → 文本项目。
//! 文本项目按 `list` 横向均分；单击某一项切换选中项，滑块带阻尼平移动画。

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use cloud_ui_core::{Node, NodeId, NodeKind, Rect, SizeSpec};
use cloud_ui_render::{Color, Element, FontSlot, HitShape, Region};

use super::View;

/// 滑块平移到新选中项的时长。
const BUTTON_SLIDE_RAIL_ANIMATION: Duration = Duration::from_millis(220);

#[derive(Debug, Clone, Copy)]
struct ButtonSlideRailAnimation {
    target: usize,
    position: f32,
    from: f32,
    to: f32,
    started: Instant,
    running: bool,
}

thread_local! {
    static BUTTON_SLIDE_RAIL_ANIMATIONS: RefCell<HashMap<String, ButtonSlideRailAnimation>> =
        RefCell::new(HashMap::new());
}

/// 返回当前滑块位置（单位是项目下标，可为小数）。
fn slide_position(name: &str, selected: usize, count: usize) -> f32 {
    if count == 0 {
        return 0.0;
    }
    let target = selected.min(count - 1);
    BUTTON_SLIDE_RAIL_ANIMATIONS.with(|animations| {
        let now = Instant::now();
        let mut animations = animations.borrow_mut();
        let animation = animations
            .entry(name.to_owned())
            .or_insert(ButtonSlideRailAnimation {
                target,
                position: target as f32,
                from: target as f32,
                to: target as f32,
                started: now,
                running: false,
            });
        if animation.target != target {
            animation.from = animation.position;
            animation.to = target as f32;
            animation.target = target;
            animation.started = now;
            animation.running = true;
        }
        if animation.running {
            let elapsed = now.duration_since(animation.started).as_secs_f32();
            let t = (elapsed / BUTTON_SLIDE_RAIL_ANIMATION.as_secs_f32()).min(1.0);
            if t >= 1.0 {
                animation.position = animation.to;
                animation.running = false;
            } else {
                animation.position =
                    animation.from + (animation.to - animation.from) * super::ease_out(t);
                super::FILL_ANIMATING.with(|flag| flag.set(true));
            }
        }
        animation.position.clamp(0.0, (count - 1) as f32)
    })
}

/// 按钮滑轨样式。
#[derive(Debug, Clone)]
pub struct ButtonSlideRailStyle {
    /// 要显示的文字项目；顺序就是点击后的下标顺序。
    pub list: Vec<String>,

    /// 当前选中项；越界时夹到最后一项。
    pub selected: usize,

    /// 控件总宽；AppLayout 里通常用 `"width": "100%"` 覆盖。
    pub width: f32,

    /// 控件总高。
    pub height: f32,

    /// 外框与项目之间的留白。
    pub padding: f32,

    /// 相邻项目之间的间距。
    pub gap: f32,

    /// 外框圆角。
    pub radius: f32,

    /// 外框颜色。
    pub border_color: Color,

    /// 外框线宽（物理像素，正数至少 1px，不随 DPI 缩放）。
    pub border_width: f32,

    /// 内部填充色。
    pub back_color: Color,

    /// 滑块颜色。
    pub slider_color: Color,

    /// 滑块相对项目矩形的内缩。
    pub thumb_inset: f32,

    /// 文本字号。
    pub text_size: f32,

    /// 普通项目文字色。
    pub normal_item_color: Color,

    /// 选中项目文字色。
    pub selected_item_color: Color,

    /// 是否可点击 / 滚轮切换；`false` 时颜色转灰并屏蔽交互。
    pub enabled: bool,
}

impl Default for ButtonSlideRailStyle {
    fn default() -> Self {
        let border_color = Color::rgb(70, 70, 82);
        Self {
            list: Vec::new(),
            selected: 0,
            width: 220.0,
            height: 40.0,
            padding: 4.0,
            gap: 2.0,
            radius: 12.0,
            border_color,
            border_width: 1.0,
            back_color: Color::rgb(40, 40, 50),
            slider_color: border_color,
            thumb_inset: 3.0,
            text_size: 14.0,
            normal_item_color: Color::rgb(190, 190, 200),
            selected_item_color: Color::rgb(245, 245, 250),
            enabled: true,
        }
    }
}

impl View {
    /// 一组可点击的文字项目；选中项由调用方每帧写入 `style.selected`。
    pub fn button_slide_rail(
        &mut self,
        name: impl Into<String>,
        style: ButtonSlideRailStyle,
    ) -> NodeId {
        let name = name.into();
        let position = slide_position(&name, style.selected, style.list.len());
        let mut node = Node::new(NodeKind::Control);
        node.width = SizeSpec::Fixed(style.width.max(1.0));
        node.height = SizeSpec::Fixed(style.height.max(1.0));
        self.push(
            node,
            super::Widget::ButtonSlideRail {
                name,
                style,
                position,
            },
        )
    }
}

/// 绘制按钮滑轨并登记每个项目的点击区域。
#[allow(clippy::too_many_arguments)]
pub(super) fn add(
    elements: &mut Vec<Element>,
    regions: &mut Vec<Region>,
    rect: Rect,
    drawn: (f32, f32),
    clip: Option<Rect>,
    name: &str,
    style: &ButtonSlideRailStyle,
    position: f32,
    scale: f32,
    measure: &mut dyn FnMut(&str, FontSlot, f32) -> (f32, f32),
) {
    let x = rect.x;
    let y = rect.y;
    let width = rect.width.max(1.0);
    let height = rect.height.max(1.0);
    let radius = style.radius.min(width.min(height) / 2.0).max(0.0);

    let border_color = if style.enabled {
        style.border_color
    } else {
        super::disabled_color(style.border_color)
    };
    let back_color = if style.enabled {
        style.back_color
    } else {
        super::disabled_color(style.back_color)
    };
    let slider_color = if style.enabled {
        style.slider_color
    } else {
        super::disabled_color(style.slider_color)
    };
    let normal_item_color = if style.enabled {
        style.normal_item_color
    } else {
        super::disabled_color(style.normal_item_color)
    };
    let selected_item_color = if style.enabled {
        style.selected_item_color
    } else {
        super::disabled_color(style.selected_item_color)
    };

    // 外层边框 + 内部填充。
    elements.push(Element::Rect {
        x,
        y,
        width,
        height,
        radius,
        color: border_color,
    });
    let border = super::border_points(style.border_width, scale).min(width.min(height) / 2.0);
    let inner_x = x + border;
    let inner_y = y + border;
    let inner_width = (width - border * 2.0).max(0.0);
    let inner_height = (height - border * 2.0).max(0.0);
    let inner_radius = (radius - border).max(0.0);
    elements.push(Element::Rect {
        x: inner_x,
        y: inner_y,
        width: inner_width,
        height: inner_height,
        radius: inner_radius,
        color: back_color,
    });

    let count = style.list.len();
    if count == 0 {
        return;
    }

    let inset = border + style.padding.max(0.0);
    let content_x = x + inset;
    let content_y = y + inset;
    let content_width = (width - inset * 2.0).max(0.0);
    let content_height = (height - inset * 2.0).max(0.0);
    let gap = style.gap.max(0.0);
    let total_gap = gap * (count.saturating_sub(1)) as f32;
    let item_width = ((content_width - total_gap) / count as f32).max(1.0);
    let item_radius = inner_radius
        .min(item_width.min(content_height) / 2.0)
        .max(0.0);
    let mut items = Vec::with_capacity(count);
    for (index, text) in style.list.iter().enumerate() {
        let item = Rect::new(
            content_x + index as f32 * (item_width + gap),
            content_y,
            item_width,
            content_height,
        );
        let shape = HitShape::RoundRect {
            x: item.x,
            y: item.y,
            width: item.width,
            height: item.height,
            radius: item_radius,
        };
        let shape = super::shift_shape(shape, drawn);
        if let Some(shape) = super::clip_shape(shape, clip) {
            let mut region = Region::new(format!("{name}.button_slide_rail.{index}"), shape, false);
            if style.enabled {
                region.handlers.push((
                    "button_slide_rail_index".to_owned(),
                    format!("{name}\u{1f}{index}"),
                ));
                region
                    .handlers
                    .push(("button_slide_rail_wheel".to_owned(), name.to_owned()));
            } else {
                region.handlers.push(("disabled".to_owned(), String::new()));
            }
            regions.push(region);
        }
        items.push((item, text));
    }

    // 滑块先画，文字后画，保证文字始终可见。`position` 是动画中的小数下标。
    let position = position.clamp(0.0, (count - 1) as f32);
    let selected = style.selected.min(count - 1);
    let thumb_inset = style
        .thumb_inset
        .max(0.0)
        .min(item_width.min(content_height) / 2.0);
    let thumb_x = content_x + position * (item_width + gap) + thumb_inset;
    elements.push(Element::Rect {
        x: thumb_x,
        y: content_y + thumb_inset,
        width: (item_width - thumb_inset * 2.0).max(0.0),
        height: (content_height - thumb_inset * 2.0).max(0.0),
        radius: (item_radius - thumb_inset).max(0.0),
        color: slider_color,
    });

    for (index, (item, text)) in items.iter().enumerate() {
        let color = if index == selected {
            selected_item_color
        } else {
            normal_item_color
        };
        let (icon, label) = split_leading_emoji(text);
        let icon_size = style.text_size + 3.0;
        let (icon_width, icon_height) = if icon.is_empty() {
            (0.0, 0.0)
        } else {
            measure(icon, FontSlot::Candidate, icon_size)
        };
        let (label_width, label_height) = measure(label, FontSlot::Candidate, style.text_size);
        let icon_gap = if icon.is_empty() { 0.0 } else { 2.0 };
        let total = icon_width + icon_gap + label_width;
        let start_x = item.x + (item.width - total) / 2.0;
        if !icon.is_empty() {
            elements.push(Element::Text {
                x: start_x,
                y: item.y + (item.height - icon_height) / 2.0,
                text: icon.to_owned(),
                size: icon_size,
                slot: FontSlot::Candidate,
                family: None,
                ligatures: false,
                color,
                italic: false,
            });
        }
        elements.push(Element::Text {
            x: start_x + icon_width + icon_gap,
            y: item.y + (item.height - label_height) / 2.0,
            text: label.to_owned(),
            size: style.text_size,
            slot: FontSlot::Candidate,
            family: None,
            ligatures: false,
            color,
            italic: false,
        });
    }
}

/// 把导航项开头的 emoji 与后面的中文 / ASCII 文字分开。
///
/// 彩色 emoji 在小字号下底部容易被裁掉几个像素；单独用略大的字号画 emoji，
/// 文字仍保持原来的字号。
fn split_leading_emoji(text: &str) -> (&str, &str) {
    let mut end = 0;
    for character in text.chars() {
        if character.is_ascii() || ('\u{3400}'..='\u{9FFF}').contains(&character) {
            break;
        }
        end += character.len_utf8();
    }
    text.split_at(end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_item_gets_a_region_with_its_index() {
        let mut view = View::new(220.0, 160.0);
        view.button_slide_rail(
            "nav",
            ButtonSlideRailStyle {
                list: vec!["甲".to_owned(), "乙".to_owned(), "丙".to_owned()],
                selected: 1,
                ..ButtonSlideRailStyle::default()
            },
        );
        let document =
            view.build(|text, _slot, size| (text.chars().count() as f32 * size * 0.5, size));
        let names: Vec<&str> = document
            .regions
            .iter()
            .map(|region| region.name.as_str())
            .collect();
        assert_eq!(
            names,
            [
                "nav.button_slide_rail.0",
                "nav.button_slide_rail.1",
                "nav.button_slide_rail.2"
            ]
        );
        assert_eq!(
            document.regions[1].handlers,
            [
                (
                    "button_slide_rail_index".to_owned(),
                    "nav\u{1f}1".to_owned()
                ),
                ("button_slide_rail_wheel".to_owned(), "nav".to_owned())
            ]
        );
        assert!(document.elements.iter().any(|element| matches!(
            element,
            Element::Rect { color, .. } if *color == ButtonSlideRailStyle::default().slider_color
        )));
    }

    #[test]
    fn slider_color_defaults_to_border_color() {
        let style = ButtonSlideRailStyle::default();
        assert_eq!(style.slider_color, style.border_color);
    }

    #[test]
    fn draws_border_back_slider_then_text_with_custom_colors() {
        let border = Color::rgb(0x11, 0x22, 0x33);
        let back = Color::rgb(0x44, 0x55, 0x66);
        let slider = Color::rgb(0x77, 0x88, 0x99);
        let selected_text = Color::rgb(0xaa, 0xbb, 0xcc);
        let normal_text = Color::rgb(0xdd, 0xee, 0xff);
        let mut view = View::new(220.0, 160.0);
        view.button_slide_rail(
            "nav",
            ButtonSlideRailStyle {
                list: vec!["甲".to_owned(), "乙".to_owned()],
                selected: 1,
                border_color: border,
                back_color: back,
                slider_color: slider,
                selected_item_color: selected_text,
                normal_item_color: normal_text,
                ..ButtonSlideRailStyle::default()
            },
        );
        let document =
            view.build(|text, _slot, size| (text.chars().count() as f32 * size * 0.5, size));
        let rects: Vec<Color> = document
            .elements
            .iter()
            .filter_map(|element| match element {
                Element::Rect { color, .. } => Some(*color),
                _ => None,
            })
            .collect();
        let border_at = rects.iter().position(|color| *color == border).unwrap();
        let back_at = rects.iter().position(|color| *color == back).unwrap();
        let slider_at = rects.iter().position(|color| *color == slider).unwrap();
        assert!(border_at < back_at && back_at < slider_at);
        let text_color = |needle: &str| {
            document
                .elements
                .iter()
                .find_map(|element| match element {
                    Element::Text { text, color, .. } if text == needle => Some(*color),
                    _ => None,
                })
                .unwrap()
        };
        assert_eq!(text_color("甲"), normal_text);
        assert_eq!(text_color("乙"), selected_text);
    }
}
