//! 方格控件：把一组带逻辑坐标的文字格子等比缩放到可用区域并居中。
//!
//! 每格的内容、坐标、字体槽、选中态由后端每帧给出；左键 / 右键 / 悬停事件由
//! `AppLayout` 按区域名与几何坐标转换成 `LayoutEvent`。

use std::cell::RefCell;
use std::rc::Rc;

use cloud_ui_core::{Node, NodeId, NodeKind, Rect, SizeSpec};
use cloud_ui_render::{CONTROL_RADIUS, Color, Element, FontSlot, HitShape, Region};

use super::{Theme, View, clip_shape};

/// 格子可选的字体槽。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TileSlot {
    /// 普通符号：跟随候选项字体槽。
    #[default]
    Candidate,

    /// 框线字符等需要专用字族时使用序号槽。
    ItemNumber,
}

impl TileSlot {
    fn font_slot(self) -> FontSlot {
        match self {
            Self::Candidate => FontSlot::Candidate,
            Self::ItemNumber => FontSlot::ItemNumber,
        }
    }
}

/// 格子类型，决定配色与字号规则。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TileKind {
    /// 普通符号格：面板底色，悬停强调色描边。
    #[default]
    Glyph,

    /// 控制格：次要底色，选中时强调色底。
    Control,
}

/// 一格数据。
#[derive(Debug, Clone, PartialEq)]
pub struct TileItem {
    /// 格子文字。
    pub text: String,

    /// 逻辑坐标（左上角，单位为 `grid_width × grid_height` 坐标系）。
    pub x: f32,
    pub y: f32,

    /// 字体槽。
    pub slot: TileSlot,

    /// 是否选中（仅控制格使用）。
    pub selected: bool,

    /// 格子类型。
    pub kind: TileKind,
}

/// 方格控件样式。
#[derive(Debug, Clone)]
pub struct TileGridStyle {
    /// 逻辑坐标系宽度。
    pub grid_width: f32,

    /// 逻辑坐标系高度。
    pub grid_height: f32,

    /// 一格在逻辑坐标系里的边长。
    pub tile_size: f32,

    /// 控件外圈留白（点）。
    pub padding: f32,

    /// 显式字号；`None` 时按格宽自动计算。
    pub text_size: Option<f32>,

    /// 格子圆角。
    pub radius: f32,

    /// 普通格底色。
    pub background: Color,

    /// 普通格悬停底色。
    pub hover_background: Color,

    /// 普通格悬停描边色。
    pub hover_border: Color,

    /// 普通符号格悬停时的文字色。
    pub hover_text: Color,

    /// 控制格常态底色。
    pub control_background: Color,

    /// 控制格悬停底色。
    pub control_hover_background: Color,

    /// 控制格选中底色。
    pub control_selected_background: Color,

    /// 文字色。
    pub text: Color,

    /// 控制格选中时的文字色。
    pub selected_text: Color,
}

impl TileGridStyle {
    /// 从主题生成一套缺省配色。
    pub fn from_theme(theme: &Theme) -> Self {
        Self {
            grid_width: 100.0,
            grid_height: 100.0,
            tile_size: 10.0,
            padding: 0.0,
            text_size: None,
            radius: CONTROL_RADIUS,
            background: theme.background,
            hover_background: theme.surface_alt,
            hover_border: theme.accent,
            hover_text: theme.text,
            control_background: theme.surface_alt,
            control_hover_background: theme.border,
            control_selected_background: theme.accent,
            text: theme.text,
            selected_text: theme.accent_text,
        }
    }
}

impl Default for TileGridStyle {
    fn default() -> Self {
        Self::from_theme(&Theme::default())
    }
}

/// 控件在每帧生成后写回各格的文档坐标矩形，供 `AppLayout` 做悬停与右键命中。
pub(crate) type TileGridGeometry = Rc<RefCell<Vec<Rect>>>;

impl View {
    /// 添加一组方格。
    ///
    /// 控件铺满父容器（百分比 100%）；需要固定尺寸时由调用方
    /// `set_width` / `set_height` 覆盖。
    pub fn tile_grid(
        &mut self,
        name: impl Into<String>,
        style: TileGridStyle,
        items: Vec<TileItem>,
        geometry: TileGridGeometry,
    ) -> NodeId {
        let mut node = Node::new(NodeKind::Control);
        node.width = SizeSpec::Percent(1.0);
        node.height = SizeSpec::Percent(1.0);
        self.push(
            node,
            super::Widget::TileGrid {
                name: name.into(),
                style,
                items,
                geometry,
            },
        )
    }
}

/// 绘制方格并登记每格命中区域。
#[allow(clippy::too_many_arguments)]
pub(super) fn add(
    elements: &mut Vec<Element>,
    regions: &mut Vec<Region>,
    rect: Rect,
    drawn: (f32, f32),
    clip: Option<Rect>,
    name: &str,
    style: &TileGridStyle,
    items: &[TileItem],
    geometry: &TileGridGeometry,
    pointer: Option<(f32, f32)>,
    dpi_scale: f32,
    measure: &mut dyn FnMut(&str, FontSlot, f32) -> (f32, f32),
) {
    geometry.borrow_mut().clear();
    if items.is_empty() {
        return;
    }
    let padding = style.padding.max(0.0);
    let content = Rect::new(
        rect.x + padding,
        rect.y + padding,
        (rect.width - padding * 2.0).max(0.0),
        (rect.height - padding * 2.0).max(0.0),
    );
    let grid_width = style.grid_width.max(0.1);
    let grid_height = style.grid_height.max(0.1);
    let scale = (content.width / grid_width)
        .min(content.height / grid_height)
        .max(0.1);
    let width = grid_width * scale;
    let height = grid_height * scale;
    let origin = (
        content.x + (content.width - width) / 2.0,
        content.y + (content.height - height) / 2.0,
    );

    for (index, item) in items.iter().enumerate() {
        let tile = Rect::new(
            origin.0 + item.x * scale,
            origin.1 + item.y * scale,
            style.tile_size * scale,
            style.tile_size * scale,
        );
        let document_rect = Rect::new(drawn.0 + tile.x, drawn.1 + tile.y, tile.width, tile.height);
        geometry.borrow_mut().push(document_rect);
        let hovered = pointer.is_some_and(|(x, y)| {
            x >= document_rect.x
                && x < document_rect.x + document_rect.width
                && y >= document_rect.y
                && y < document_rect.y + document_rect.height
        });
        let radius = style.radius.min(tile.width.min(tile.height) / 2.0).max(0.0);
        // 悬停过渡沿用文本按钮的 120ms 进度；同一时间只让正在变化的格子触发 16ms 重绘。
        // 动画状态按格子的类型 / 逻辑坐标 / 文字标识，不能按项下标：数据增删时同一项的下标会变，
        // 旧悬停进度会被别处的格子继承。控制格选中态变化不换 key，悬停过渡保持连续。
        let kind = match item.kind {
            TileKind::Glyph => "glyph",
            TileKind::Control => "control",
        };
        let key = format!(
            "{name}.tile_grid.{kind}:{}:{}:{}",
            item.x.to_bits(),
            item.y.to_bits(),
            item.text
        );
        let progress = super::hover_progress(&key, hovered);

        let (text_color, text_size) = match item.kind {
            TileKind::Glyph => {
                let background =
                    super::lerp_color(style.background, style.hover_background, progress);
                elements.push(Element::Rect {
                    x: tile.x,
                    y: tile.y,
                    width: tile.width,
                    height: tile.height,
                    radius,
                    color: background,
                });
                if progress > 0.0 && style.hover_border.a > 0 {
                    let alpha = (f32::from(style.hover_border.a) * progress)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                    let commands = super::ring_path(
                        tile.x,
                        tile.y,
                        tile.width,
                        tile.height,
                        radius,
                        super::border_points(1.0, dpi_scale),
                    );
                    if !commands.is_empty() {
                        elements.push(Element::Path {
                            commands,
                            color: Color::rgba(
                                style.hover_border.r,
                                style.hover_border.g,
                                style.hover_border.b,
                                alpha,
                            ),
                        });
                    }
                }
                let characters = item.text.chars().count().max(1) as f32;
                let size = if characters > 1.0 {
                    (tile.width * 0.38).max(8.0)
                } else {
                    (tile.width * 0.58).clamp(10.0, 30.0)
                };
                (
                    super::lerp_color(style.text, style.hover_text, progress),
                    size,
                )
            }
            TileKind::Control => {
                let (background, color) = if item.selected {
                    (style.control_selected_background, style.selected_text)
                } else {
                    (
                        super::lerp_color(
                            style.control_background,
                            style.control_hover_background,
                            progress,
                        ),
                        style.text,
                    )
                };
                elements.push(Element::Rect {
                    x: tile.x,
                    y: tile.y,
                    width: tile.width,
                    height: tile.height,
                    radius,
                    color: background,
                });
                (color, (tile.width * 0.34).clamp(9.0, 14.0))
            }
        };
        let text_size = style.text_size.unwrap_or(text_size).max(1.0);
        let slot = item.slot.font_slot();
        let (text_width, text_height) = measure(&item.text, slot, text_size);
        elements.push(Element::Text {
            x: tile.x + (tile.width - text_width).max(0.0) / 2.0,
            y: tile.y + (tile.height - text_height).max(0.0) / 2.0,
            text: item.text.clone(),
            size: text_size,
            slot,
            family: None,
            ligatures: false,
            color: text_color,
            italic: false,
        });
        let shape = super::shift_shape(
            HitShape::RoundRect {
                x: tile.x,
                y: tile.y,
                width: tile.width,
                height: tile.height,
                radius,
            },
            drawn,
        );
        if let Some(shape) = clip_shape(shape, clip) {
            regions.push(Region::new(
                format!("{name}.tile_grid.{index}"),
                shape,
                false,
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cloud_ui_render::{Color, Element, FontSlot, HitShape};
    use std::time::Duration;

    fn approximate(actual: f32, expected: f32) {
        assert!(
            (actual - expected).abs() < 0.01,
            "期望 {expected}，实际 {actual}"
        );
    }

    #[test]
    fn scales_and_centers_items_inside_padding() {
        let geometry = Rc::new(RefCell::new(Vec::new()));
        let mut view = View::new(200.0, 160.0);
        view.tile_grid(
            "grid",
            TileGridStyle {
                grid_width: 100.0,
                grid_height: 50.0,
                tile_size: 10.0,
                padding: 10.0,
                ..TileGridStyle::default()
            },
            vec![TileItem {
                text: "A".to_owned(),
                x: 10.0,
                y: 20.0,
                slot: TileSlot::Candidate,
                selected: false,
                kind: TileKind::Glyph,
            }],
            Rc::clone(&geometry),
        );
        let document = view.build(|text, _slot, size| (text.chars().count() as f32 * size, size));
        let rects = geometry.borrow();
        assert_eq!(rects.len(), 1);
        // scale = min((200-20)/100, (160-20)/50) = 1.8
        approximate(rects[0].x, 28.0);
        approximate(rects[0].y, 71.0);
        approximate(rects[0].width, 18.0);
        approximate(rects[0].height, 18.0);
        let region = document
            .regions
            .iter()
            .find(|region| region.name == "grid.tile_grid.0")
            .expect("每格应登记区域");
        match &region.shape {
            HitShape::RoundRect {
                x,
                y,
                width,
                height,
                ..
            } => {
                approximate(*x, 28.0);
                approximate(*y, 71.0);
                approximate(*width, 18.0);
                approximate(*height, 18.0);
            }
            other => panic!("应为圆角矩形，实际 {other:?}"),
        }
    }

    #[test]
    fn glyph_hover_and_control_selected_use_configured_colors_and_slots() {
        let background = Color::rgb(1, 2, 3);
        let hover_background = Color::rgb(4, 5, 6);
        let hover_border = Color::rgb(7, 8, 9);
        let control_background = Color::rgb(10, 11, 12);
        let selected_background = Color::rgb(13, 14, 15);
        let text_color = Color::rgb(16, 17, 18);
        let selected_text = Color::rgb(19, 20, 21);
        let style = TileGridStyle {
            grid_width: 100.0,
            grid_height: 100.0,
            tile_size: 10.0,
            padding: 0.0,
            text_size: None,
            radius: 6.0,
            background,
            hover_background,
            hover_border,
            hover_text: text_color,
            control_background,
            control_hover_background: Color::rgb(22, 23, 24),
            control_selected_background: selected_background,
            text: text_color,
            selected_text,
        };
        let geometry = Rc::new(RefCell::new(Vec::new()));
        let mut view = View::new(200.0, 160.0);
        view.tile_grid(
            "grid",
            style,
            vec![
                TileItem {
                    text: "┌".to_owned(),
                    x: 0.0,
                    y: 0.0,
                    slot: TileSlot::ItemNumber,
                    selected: false,
                    kind: TileKind::Glyph,
                },
                TileItem {
                    text: "无".to_owned(),
                    x: 10.0,
                    y: 0.0,
                    slot: TileSlot::Candidate,
                    selected: true,
                    kind: TileKind::Control,
                },
            ],
            Rc::clone(&geometry),
        );
        // 第一格位于 (20, 0)..(36, 16)，指针放进去。
        view.pointer(25.0, 5.0);
        let document = view.build(|text, _slot, size| (text.chars().count() as f32 * size, size));
        let colors: Vec<Color> = document
            .elements
            .iter()
            .filter_map(|element| match element {
                Element::Rect { color, .. } => Some(*color),
                _ => None,
            })
            .collect();
        assert!(colors.contains(&hover_background));
        assert!(colors.contains(&selected_background));
        assert!(!colors.contains(&background), "悬停格不画常态底色");
        assert!(
            !colors.contains(&control_background),
            "选中控制格不画常态底色"
        );
        assert!(
            document.elements.iter().any(|element| matches!(
                element,
                Element::Path { color, .. } if *color == hover_border
            )),
            "悬停描边应画成完整强调色边框"
        );

        let glyph_text = document
            .elements
            .iter()
            .find(|element| matches!(element, Element::Text { text, .. } if text == "┌"))
            .expect("符号文字");
        match glyph_text {
            Element::Text { slot, size, .. } => {
                assert_eq!(*slot, FontSlot::ItemNumber);
                // 16 * 0.58 = 9.28，夹到最小值 10。
                approximate(*size, 10.0);
            }
            _ => unreachable!(),
        }
        let control_text = document
            .elements
            .iter()
            .find(|element| matches!(element, Element::Text { text, .. } if text == "无"))
            .expect("控制文字");
        match control_text {
            Element::Text { color, .. } => assert_eq!(*color, selected_text),
            _ => unreachable!(),
        }
    }

    #[test]
    fn hover_only_highlights_the_tile_under_the_pointer() {
        let geometry = Rc::new(RefCell::new(Vec::new()));
        let mut view = View::new(100.0, 100.0);
        view.tile_grid(
            "grid",
            TileGridStyle {
                grid_width: 100.0,
                grid_height: 100.0,
                tile_size: 20.0,
                ..TileGridStyle::default()
            },
            vec![TileItem {
                text: "A".to_owned(),
                x: 0.0,
                y: 0.0,
                slot: TileSlot::Candidate,
                selected: false,
                kind: TileKind::Glyph,
            }],
            Rc::clone(&geometry),
        );
        view.pointer(50.0, 50.0);
        let document = view.build(|text, _slot, size| (text.chars().count() as f32 * size, size));
        let style = TileGridStyle::default();
        assert!(document.elements.iter().any(|element| matches!(
            element,
            Element::Rect { color, .. } if *color == style.background
        )));
        assert!(
            !document
                .elements
                .iter()
                .any(|element| matches!(element, Element::Path { .. }))
        );
    }

    #[test]
    fn hover_state_follows_tile_identity_when_items_reflow() {
        let background = Color::rgb(10, 20, 30);
        let hover_background = Color::rgb(40, 50, 60);
        let control_background = Color::rgb(11, 12, 13);
        let control_hover_background = Color::rgb(70, 80, 90);
        let style = TileGridStyle {
            grid_width: 100.0,
            grid_height: 100.0,
            tile_size: 20.0,
            padding: 0.0,
            text_size: None,
            radius: 6.0,
            background,
            hover_background,
            hover_border: Color::rgba(0, 0, 0, 0),
            hover_text: Color::rgb(4, 5, 6),
            control_background,
            control_hover_background,
            control_selected_background: Color::rgb(17, 18, 19),
            text: Color::rgb(1, 2, 3),
            selected_text: Color::rgb(20, 21, 22),
        };
        let geometry = Rc::new(RefCell::new(Vec::new()));
        let build = |items: Vec<TileItem>| {
            let mut view = View::new(100.0, 100.0);
            view.tile_grid("reflow-grid", style.clone(), items, Rc::clone(&geometry));
            // 指针一直停在右侧控制格上。
            view.pointer(90.0, 10.0);
            let document =
                view.build(|text, _slot, size| (text.chars().count() as f32 * size, size));
            let colors: Vec<Color> = document
                .elements
                .iter()
                .filter_map(|element| match element {
                    Element::Rect { color, .. } => Some(*color),
                    _ => None,
                })
                .collect();
            (document.animating, colors)
        };
        let glyph = |text: &str, x: f32| TileItem {
            text: text.to_owned(),
            x,
            y: 0.0,
            slot: TileSlot::Candidate,
            selected: false,
            kind: TileKind::Glyph,
        };
        let control = TileItem {
            text: "无".to_owned(),
            x: 80.0,
            y: 0.0,
            slot: TileSlot::Candidate,
            selected: false,
            kind: TileKind::Control,
        };

        // 第一帧：控制格在下标 1，被指针悬停。
        let (_, colors) = build(vec![glyph("あ", 0.0), control.clone()]);
        assert_eq!(colors, vec![background, control_hover_background]);

        // 第二帧：前面插入一格，控制格下标变成 2；下标 1 的新符号格不应继承控制格的悬停进度。
        let (animating, colors) = build(vec![glyph("あ", 0.0), glyph("い", 20.0), control]);
        assert_eq!(
            colors,
            vec![background, background, control_hover_background],
            "新插入的符号格保持常态底色"
        );
        assert!(!animating, "下标复用的格子不应触发悬停过渡动画");
    }

    #[test]
    fn hover_fades_in_and_out_and_drives_animation_frames() {
        let background = Color::rgb(10, 20, 30);
        let hover_background = Color::rgb(40, 50, 60);
        let hover_border = Color::rgb(70, 80, 90);
        let text = Color::rgb(1, 2, 3);
        let hover_text = Color::rgb(4, 5, 6);
        let style = TileGridStyle {
            grid_width: 100.0,
            grid_height: 100.0,
            tile_size: 20.0,
            padding: 0.0,
            text_size: None,
            radius: 6.0,
            background,
            hover_background,
            hover_border,
            hover_text,
            control_background: Color::rgb(11, 12, 13),
            control_hover_background: Color::rgb(14, 15, 16),
            control_selected_background: Color::rgb(17, 18, 19),
            text,
            selected_text: Color::rgb(20, 21, 22),
        };
        let geometry = Rc::new(RefCell::new(Vec::new()));
        let build = |pointer: Option<(f32, f32)>| {
            let mut view = View::new(100.0, 100.0);
            view.tile_grid(
                "anim-grid",
                style.clone(),
                vec![TileItem {
                    text: "A".to_owned(),
                    x: 0.0,
                    y: 0.0,
                    slot: TileSlot::Candidate,
                    selected: false,
                    kind: TileKind::Glyph,
                }],
                Rc::clone(&geometry),
            );
            if let Some((x, y)) = pointer {
                view.pointer(x, y);
            }
            let document =
                view.build(|text, _slot, size| (text.chars().count() as f32 * size, size));
            let rect = document
                .elements
                .iter()
                .find_map(|element| match element {
                    Element::Rect { color, .. } => Some(*color),
                    _ => None,
                })
                .expect("背景矩形");
            let text_color = document
                .elements
                .iter()
                .find_map(|element| match element {
                    Element::Text { color, .. } => Some(*color),
                    _ => None,
                })
                .expect("文字颜色");
            let border_alpha = document.elements.iter().find_map(|element| match element {
                Element::Path { color, .. } => Some(color.a),
                _ => None,
            });
            (document.animating, rect, text_color, border_alpha)
        };

        // 先以未悬停状态建立动画状态。
        let (animating, rect, _, border) = build(None);
        assert!(!animating);
        assert_eq!(rect, background);
        assert_eq!(border, None);

        let (animating, _, _, _) = build(Some((10.0, 10.0)));
        assert!(animating, "进入格子后应启动 120ms 过渡");
        std::thread::sleep(Duration::from_millis(45));
        let (animating, rect, text_color, border_alpha) = build(Some((10.0, 10.0)));
        assert!(animating, "过渡中应继续请求重绘");
        assert!(rect.r > background.r && rect.r < hover_background.r);
        assert!(text_color.r > text.r && text_color.r < hover_text.r);
        assert!(border_alpha.is_some_and(|alpha| alpha > 0 && alpha < 255));

        std::thread::sleep(Duration::from_millis(100));
        let (animating, rect, text_color, border_alpha) = build(Some((10.0, 10.0)));
        assert!(!animating, "120ms 后过渡结束");
        assert_eq!(rect, hover_background);
        assert_eq!(text_color, hover_text);
        assert_eq!(border_alpha, Some(255));

        let (animating, _, _, _) = build(None);
        assert!(animating, "移出格子后应启动淡出");
        std::thread::sleep(Duration::from_millis(140));
        let (animating, rect, text_color, border_alpha) = build(None);
        assert!(!animating, "淡出结束后停止重绘");
        assert_eq!(rect, background);
        assert_eq!(text_color, text);
        assert_eq!(border_alpha, None);
    }
}
