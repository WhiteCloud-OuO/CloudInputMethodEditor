//! 脚本窗口 / 面板的内容：一份**声明式**的元素表（display list）。
//!
//! 脚本跑在 Server 的工人线程上，窗口在 UI 线程上：两边不能直接互相调用，所以脚本不「画」，
//! 只交一份数据（坐标一律是**点**、左上角原点），由 UI 线程经 [`crate::Renderer::render_document`]
//! 一次性出图。元素就是渲染器那几类：`rect`（含圆角 / 圆）/ `line` / `text` / `svg` / `img` / `path` /
//! `window_icon`（按设备像素对齐的窗口字形）。
//!
//! 内容变了就整份替换（没有「只改某一个元素」的口子）—— 与窗口的渲染模型一致：一块内存区域 = 一帧。

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use i_overlay::core::fill_rule::FillRule;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::single::SingleFloatOverlay;
use tiny_skia::{PathBuilder, Pixmap};

use crate::color::Color;
use crate::control::{
    FlatSvgButton, Label, LabelRun, Panel, ScrollAxis, ScrollBar, StaticImage, StaticShape,
    TextBlock, TextBox, TextEdit,
};

/// 一个静态文本控件的新内容：`label` 要带每段颜色的 runs，`text_block` 是整段文字。
#[derive(Debug, Clone)]
pub enum StaticTextContent {
    Text(String),
    Runs(Vec<LabelRun>),
}

/// 一份内容：内容区尺寸（点）+ 元素表（按顺序画，后面的盖前面的）。
#[derive(Clone)]
pub struct Document {
    /// 内容区宽（点）。
    pub width: f32,

    /// 内容区高（点）。
    pub height: f32,

    /// 要画的元素；空表就是一块空面板。
    pub elements: Vec<Element>,

    /// 可交互的**区域**（点击 / 拖拽的命中范围）；空表 = 没有区域（元素仍可单独命中）。
    pub regions: Vec<Region>,

    /// JSON 布局里的控件名：名字 → 元素路径；脚本 / 事件按它认控件。
    pub control_names: Vec<ControlName>,

    /// 子页面实例元数据：控件名 → 它属于哪个实例；普通控件没有条目。
    pub instances: HashMap<String, InstanceInfo>,

    /// 可拖拽的滚动条：几何 + 写回偏移的共享句柄。
    ///
    /// 窗口壳（`cloud_ui::app`）按下 / 拖动 / 滚轮时直接写句柄并重绘，
    /// 应用下一帧从 `ListBoxState` / `TextListState` 里读到的就是新偏移。
    pub scroll_targets: Vec<ScrollTarget>,

    /// 这一帧之后还有动画没结束；窗口壳据此在 16ms 后安排下一帧。
    pub animating: bool,
}

/// 一个子页面实例的上下文。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InstanceInfo {
    /// 子页面节点名。
    pub subpage: String,

    /// 实例路径，例如 `rows[1]`。
    pub instance: String,

    /// 数组下标。
    pub item_index: usize,

    /// `repeat.key` 的值（字符串化）；没有为 `None`。
    pub item_key: Option<String>,

    /// 实例内控件原名，例如 `title`。
    pub local_name: String,

    /// 子页面脚本的绝对路径（`Scripts/<脚本>/shared/...`）；没有为 `None`。
    pub script: Option<String>,
}

impl InstanceInfo {
    /// 事件里的完整控件路径，例如 `rows[1].title`。
    pub fn control_path(&self) -> String {
        format!("{}.{}", self.instance, self.local_name)
    }
}

/// 一个控件的名字与它在内容树里的位置（根元素从 0 开始，`children` 继续往下）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlName {
    /// 布局文件里的 `name`，同一份布局内唯一。
    pub name: String,

    /// 元素路径：`[根元素下标]` 或 `[根元素下标, 子元素下标, …]`（0 起）。
    pub path: Vec<usize>,
}

/// 一个 `text_edit` 在内容区里的位置（控件左上角，点）；嵌套在面板里时由所有父面板偏移累加。
#[derive(Debug, Clone, PartialEq)]
pub struct TextEditPlacement {
    /// 元素路径（0 起），可交给 [`Document::element_at_path`] 取回控件。
    pub path: Vec<usize>,

    /// 控件左上角的绝对内容坐标（点）。
    pub x: f32,
    pub y: f32,

    /// 列表盒等容器的裁剪矩形（左上角 + 宽高）；普通控件为 `None`。
    pub clip: Option<(f32, f32, f32, f32)>,

    /// 这一项当前是否应该显示。列表盒里尚未完整进入视口的行仍保留宿主，
    /// 但先隐藏；滚动到它时不重新建窗，避免底部新露出的行出现空编辑框。
    pub visible: bool,
}
impl Document {
    /// 内容里所有 `text_edit`（含面板里的）的绝对位置。
    pub fn text_edits(&self) -> Vec<TextEditPlacement> {
        let mut placements = Vec::new();
        collect_text_edits(
            &self.elements,
            (0.0, 0.0),
            None,
            true,
            &mut Vec::new(),
            &mut placements,
        );
        placements
    }

    /// 内容里所有 `text_box` 的绝对位置。
    pub fn text_boxes(&self) -> Vec<TextEditPlacement> {
        let mut placements = Vec::new();
        collect_text_boxes(
            &self.elements,
            (0.0, 0.0),
            None,
            true,
            &mut Vec::new(),
            &mut placements,
        );
        placements
    }
}

fn collect_text_edits(
    elements: &[Element],
    origin: (f32, f32),
    clip: Option<(f32, f32, f32, f32)>,
    visible: bool,
    path: &mut Vec<usize>,
    placements: &mut Vec<TextEditPlacement>,
) {
    for (index, element) in elements.iter().enumerate() {
        path.push(index);
        match element {
            Element::TextEdit(edit) => placements.push(TextEditPlacement {
                path: path.clone(),
                x: origin.0 + edit.x,
                y: origin.1 + edit.y,
                clip,
                visible,
            }),
            Element::Panel(panel) => collect_text_edits(
                &panel.children,
                (origin.0 + panel.x, origin.1 + panel.y),
                clip,
                visible,
                path,
                placements,
            ),
            Element::SelfDrawingPanel(panel) => {
                let panel_origin = (origin.0 + panel.x, origin.1 + panel.y);
                let panel_clip = panel.clip.then_some((
                    panel_origin.0,
                    panel_origin.1,
                    panel.width,
                    panel.height,
                ));
                collect_text_edits(
                    &panel.children,
                    panel_origin,
                    panel_clip.map_or(clip, |panel_clip| merge_clip(clip, panel_clip)),
                    visible,
                    path,
                    placements,
                )
            }
            Element::ListBox(list) => {
                let content = (
                    origin.0 + list.x + list.edge_width + list.content_gap,
                    origin.1 + list.y + list.edge_width + list.content_gap,
                    list.content_width(list.scrollbar_visible()),
                    list.viewport_height(),
                );
                let content = merge_clip(clip, content);
                for (row_index, row) in list.rows.iter().enumerate() {
                    // 路径里的行号是 `rows` 向量下标，行位置却按逻辑行号查。
                    // 窗口从中间行开始时两者不相等，混用会让整窗编辑框全部消失或叠在一起。
                    let Some((row_x, row_y)) = list.row_origin(row.index) else {
                        continue;
                    };
                    path.push(row_index);
                    collect_text_edits(
                        &row.elements,
                        (origin.0 + list.x + row_x, origin.1 + list.y + row_y),
                        content,
                        visible && list.row_visible(row),
                        path,
                        placements,
                    );
                    path.pop();
                }
            }
            _ => {}
        }
        path.pop();
    }
}

fn merge_clip(
    outer: Option<(f32, f32, f32, f32)>,
    inner: (f32, f32, f32, f32),
) -> Option<(f32, f32, f32, f32)> {
    let Some(outer) = outer else {
        return Some(inner);
    };
    let left = outer.0.max(inner.0);
    let top = outer.1.max(inner.1);
    let right = (outer.0 + outer.2).min(inner.0 + inner.2);
    let bottom = (outer.1 + outer.3).min(inner.1 + inner.3);
    if right > left && bottom > top {
        Some((left, top, right - left, bottom - top))
    } else {
        // 交集为空也要保留裁剪信息，让宿主窗口隐藏，而不是退回“不裁剪”。
        Some((left, top, 0.0, 0.0))
    }
}

fn collect_text_boxes(
    elements: &[Element],
    origin: (f32, f32),
    clip: Option<(f32, f32, f32, f32)>,
    visible: bool,
    path: &mut Vec<usize>,
    placements: &mut Vec<TextEditPlacement>,
) {
    for (index, element) in elements.iter().enumerate() {
        path.push(index);
        match element {
            Element::TextBox(edit) => placements.push(TextEditPlacement {
                path: path.clone(),
                x: origin.0 + edit.x,
                y: origin.1 + edit.y,
                clip,
                visible,
            }),
            Element::Panel(panel) => collect_text_boxes(
                &panel.children,
                (origin.0 + panel.x, origin.1 + panel.y),
                clip,
                visible,
                path,
                placements,
            ),
            Element::SelfDrawingPanel(panel) => {
                let panel_origin = (origin.0 + panel.x, origin.1 + panel.y);
                let panel_clip = panel.clip.then_some((
                    panel_origin.0,
                    panel_origin.1,
                    panel.width,
                    panel.height,
                ));
                collect_text_boxes(
                    &panel.children,
                    panel_origin,
                    panel_clip.map_or(clip, |panel_clip| merge_clip(clip, panel_clip)),
                    visible,
                    path,
                    placements,
                )
            }
            Element::ListBox(list) => {
                let content = (
                    origin.0 + list.x + list.edge_width + list.content_gap,
                    origin.1 + list.y + list.edge_width + list.content_gap,
                    list.content_width(list.scrollbar_visible()),
                    list.viewport_height(),
                );
                let content = merge_clip(clip, content);
                for (row_index, row) in list.rows.iter().enumerate() {
                    let Some((row_x, row_y)) = list.row_origin(row.index) else {
                        continue;
                    };
                    path.push(row_index);
                    collect_text_boxes(
                        &row.elements,
                        (origin.0 + list.x + row_x, origin.1 + list.y + row_y),
                        content,
                        visible && list.row_visible(row),
                        path,
                        placements,
                    );
                    path.pop();
                }
            }
            _ => {}
        }
        path.pop();
    }
}
impl Document {
    /// 按元素路径取可变元素。
    pub fn element_at_path_mut(&mut self, path: &[usize]) -> Option<&mut Element> {
        let (first, rest) = path.split_first()?;
        let mut element = self.elements.get_mut(*first)?;
        let rest = if let Element::ListBox(list) = element {
            let (row_index, rest) = rest.split_first()?;
            let row = list.rows.get_mut(*row_index)?;
            let (child_index, rest) = rest.split_first()?;
            element = row.elements.get_mut(*child_index)?;
            rest
        } else {
            rest
        };
        for index in rest {
            element = match element {
                Element::Panel(panel) => panel.children.get_mut(*index)?,
                Element::SelfDrawingPanel(panel) => panel.children.get_mut(*index)?,
                _ => return None,
            };
        }
        Some(element)
    }

    /// 按元素路径取回一个元素。
    pub fn element_at_path(&self, path: &[usize]) -> Option<&Element> {
        let (first, rest) = path.split_first()?;
        let mut element = self.elements.get(*first)?;
        let rest = if let Element::ListBox(list) = element {
            let (row_index, rest) = rest.split_first()?;
            let row = list.rows.get(*row_index)?;
            let (child_index, rest) = rest.split_first()?;
            element = row.elements.get(*child_index)?;
            rest
        } else {
            rest
        };
        for index in rest {
            element = match element {
                Element::Panel(panel) => panel.children.get(*index)?,
                Element::SelfDrawingPanel(panel) => panel.children.get(*index)?,
                _ => return None,
            };
        }
        Some(element)
    }

    /// 按元素路径找控件名（JSON 布局里每个控件都有）。
    pub fn control_name_at_path(&self, path: &[usize]) -> Option<&str> {
        self.control_names
            .iter()
            .find(|control| control.path == path)
            .map(|control| control.name.as_str())
    }

    /// 更新一个静态 `label` / `text_block` 的显示内容；只改内容，不参与命中或编辑。
    ///
    /// `label` 只接受带颜色的 `Runs`，`text_block` 只接受 `Text`；找不到、名字或内容类型不匹配时返回 `false`。
    pub fn update_static_content(&mut self, name: &str, content: StaticTextContent) -> bool {
        let Some(path) = self
            .control_names
            .iter()
            .find(|control| control.name == name)
            .map(|control| control.path.clone())
        else {
            return false;
        };
        match (self.element_at_path_mut(&path), content) {
            (Some(Element::Label(label)), StaticTextContent::Runs(runs)) => {
                label.update_content(runs);
                true
            }
            (Some(Element::TextBlock(block)), StaticTextContent::Text(text)) => {
                block.update_content(&text);
                true
            }
            _ => false,
        }
    }

    /// 改一个 `flat_svg_button` 的背景色（三个状态一起改，SVG 染色不动）。
    pub fn set_button_background(&mut self, name: &str, color: Color) -> bool {
        let Some(path) = self
            .control_names
            .iter()
            .find(|control| control.name == name)
            .map(|control| control.path.clone())
        else {
            return false;
        };
        let Some(Element::FlatSvgButton(button)) = self.element_at_path_mut(&path) else {
            return false;
        };
        button.normal.background = color;
        button.hovered.background = color;
        button.pressed.background = color;
        true
    }
}

impl Document {
    /// 只要一块 `width` × `height` 的空面板。
    pub fn empty(width: f32, height: f32) -> Self {
        Self {
            width,
            height,
            elements: Vec::new(),
            regions: Vec::new(),
            control_names: Vec::new(),
            instances: HashMap::new(),
            scroll_targets: Vec::new(),
            animating: false,
        }
    }

    /// 命中的根元素（事件里的 `element`，1 起）对应的控件名。
    pub fn control_name(&self, element: usize) -> Option<&str> {
        let index = element.checked_sub(1)?;
        self.control_names
            .iter()
            .find(|control| control.path.len() == 1 && control.path[0] == index)
            .map(|control| control.name.as_str())
    }
}

/// 窗口里的一个**区域**（region）：一块可以被鼠标点击 / 拖拽的范围。
///
/// 坐标单位跟内容一致（脚本窗口是点、悬浮工具栏是像素），`shape` 与元素的命中形状同一套。
/// 命中范围可以再**合并**（并集）与**剪除**（差集）：`combined` 里的形状只要命中就算命中，
/// `pruned` 里的形状命中就一律不算 —— 与「绿框并上蓝框」「红框减掉黑框」的几何结果一致，
/// 只是命中检测不需要把轮廓真的算出来。
#[derive(Debug, Clone, PartialEq)]
pub struct Region {
    /// 名字：同一窗口里唯一，鼠标事件里带它（`event.region`）。
    pub name: String,

    /// 命中范围（与元素命中同一套形状：矩形 / 圆角 / 圆 / 线段 / 路径）。
    pub shape: HitShape,

    /// **合并**进来的形状（并集）：任一命中就命中。
    pub combined: Vec<HitShape>,

    /// **剪除**掉的形状（差集）：任一命中就不命中（优先于原始形状与 `combined`）。
    pub pruned: Vec<HitShape>,

    /// 事件响应表：事件名（`mouse_clicked` 等）→ 处理器名；窗口事件里带 `handler`。
    pub handlers: Vec<(String, String)>,

    /// 拖这块区域时移动整块窗口；`false` = 按住它不拖窗口（留给以后元素自己处理，比如滑块）。
    pub draggable: bool,
}

impl Region {
    /// 一个只有基础形状的区域（还没有合并 / 剪除）。
    pub fn new(name: impl Into<String>, shape: HitShape, draggable: bool) -> Self {
        Self {
            name: name.into(),
            shape,
            combined: Vec::new(),
            pruned: Vec::new(),
            handlers: Vec::new(),
            draggable,
        }
    }

    /// 这个区域对某个事件声明的处理器名。扁平按钮的 `mouse_clicked` 也接受 `click` 别名，
    /// 双击接受 `double_click`；真正派发的动作名仍是 `mouse_clicked` / `mouse_double_clicked`。
    pub fn handler(&self, action: &str) -> Option<&str> {
        if let Some(handler) = self
            .handlers
            .iter()
            .find(|(name, _)| name == action)
            .map(|(_, handler)| handler.as_str())
        {
            return Some(handler);
        }
        let alias = match action {
            "mouse_clicked" => "click",
            "mouse_double_clicked" => "double_click",
            _ => return None,
        };
        self.handlers
            .iter()
            .find(|(name, _)| name == alias)
            .map(|(_, handler)| handler.as_str())
    }

    /// 点是不是落在这个区域里：先看剪除（剪掉的优先），再看原始形状与合并进来的。
    pub fn contains(&self, x: f32, y: f32) -> bool {
        if self.pruned.iter().any(|shape| shape.contains(x, y)) {
            return false;
        }
        self.shape.contains(x, y) || self.combined.iter().any(|shape| shape.contains(x, y))
    }

    /// **合并**：把 `shape` 并进这个区域（命中范围取并集）。
    pub fn combine(&mut self, shape: HitShape) {
        self.combined.push(shape);
    }

    /// **剪除**：把这个区域里的 `shape` 挖掉（命中范围取差集）。
    pub fn prune(&mut self, shape: HitShape) {
        self.pruned.push(shape);
    }

    /// **内含**：`self` 完全覆盖 `other`（`other` 减掉 `self` 之后没有面积）；空区域不算。
    pub fn contains_region(&self, other: &Region) -> bool {
        let a = self.effective_contours();
        let b = other.effective_contours();
        if a.is_empty() || b.is_empty() {
            return false;
        }
        let rest = b.overlay(&a, OverlayRule::Difference, FillRule::NonZero);
        shapes_area(&rest) <= AREA_EPSILON
    }

    /// **相交**：两块区域有**面积**上的重叠（只贴一条边不算相交，算相离）。
    pub fn intersects(&self, other: &Region) -> bool {
        let a = self.effective_contours();
        let b = other.effective_contours();
        if a.is_empty() || b.is_empty() {
            return false;
        }
        let overlap = a.overlay(&b, OverlayRule::Intersect, FillRule::NonZero);
        shapes_area(&overlap) > AREA_EPSILON
    }

    /// 实际命中轮廓：原始形状 ∪ `combined` − `pruned`（用多边形布尔运算算出来）。
    fn effective_contours(&self) -> Vec<Contour> {
        let mut subject = shape_contours(&self.shape);
        for shape in &self.combined {
            let clip = shape_contours(shape);
            subject = flatten(subject.overlay(&clip, OverlayRule::Union, FillRule::NonZero));
        }
        for shape in &self.pruned {
            let clip = shape_contours(shape);
            subject = flatten(subject.overlay(&clip, OverlayRule::Difference, FillRule::NonZero));
        }
        subject
    }
}

/// 多边形布尔运算用的轮廓（点集，自动闭合）。
type Contour = Vec<[f64; 2]>;

/// 一块有孔洞的形状（第一个轮廓是外圈，后面的圈是洞）。
type PolygonShape = Vec<Contour>;

/// 关系判断里认为「有面积」的下限（点²）。
const AREA_EPSILON: f64 = 1e-3;

/// 元素 / 区域的形状 → 多边形轮廓（圆角 / 圆 / 线段都按折线近似；路径用它自己的扁平化轮廓）。
fn shape_contours(shape: &HitShape) -> Vec<Contour> {
    match shape {
        HitShape::Rect(rect) => vec![vec![
            [f64::from(rect.x), f64::from(rect.y)],
            [f64::from(rect.x + rect.width), f64::from(rect.y)],
            [
                f64::from(rect.x + rect.width),
                f64::from(rect.y + rect.height),
            ],
            [f64::from(rect.x), f64::from(rect.y + rect.height)],
        ]],
        HitShape::RoundRect {
            x,
            y,
            width,
            height,
            radius,
        } => vec![round_rect_contour(*x, *y, *width, *height, *radius)],
        HitShape::Circle { cx, cy, radius } => vec![circle_contour(*cx, *cy, *radius)],
        HitShape::Segment {
            from,
            to,
            thickness,
        } => vec![segment_contour(*from, *to, *thickness)],
        HitShape::Path { contours } => contours
            .iter()
            .map(|contour| {
                contour
                    .iter()
                    .map(|&(x, y)| [f64::from(x), f64::from(y)])
                    .collect()
            })
            .collect(),
    }
}

/// 圆角矩形的轮廓（每个角 16 段折线）。
fn round_rect_contour(x: f32, y: f32, width: f32, height: f32, radius: f32) -> Contour {
    const ARC_SEGMENTS: usize = 16;
    let radius = f64::from(radius.min(width.min(height) * 0.5).max(0.0));
    let (x, y, width, height) = (
        f64::from(x),
        f64::from(y),
        f64::from(width),
        f64::from(height),
    );
    if radius <= 0.0 {
        return vec![
            [x, y],
            [x + width, y],
            [x + width, y + height],
            [x, y + height],
        ];
    }
    let mut points = Vec::with_capacity(ARC_SEGMENTS * 4 + 4);
    let arc = |points: &mut Contour, cx: f64, cy: f64, from: f64, to: f64| {
        for step in 1..=ARC_SEGMENTS {
            let angle = from + (to - from) * step as f64 / ARC_SEGMENTS as f64;
            points.push([cx + radius * angle.cos(), cy + radius * angle.sin()]);
        }
    };
    points.push([x + radius, y]);
    points.push([x + width - radius, y]);
    arc(
        &mut points,
        x + width - radius,
        y + radius,
        -std::f64::consts::FRAC_PI_2,
        0.0,
    );
    points.push([x + width, y + height - radius]);
    arc(
        &mut points,
        x + width - radius,
        y + height - radius,
        0.0,
        std::f64::consts::FRAC_PI_2,
    );
    points.push([x + radius, y + height]);
    arc(
        &mut points,
        x + radius,
        y + height - radius,
        std::f64::consts::FRAC_PI_2,
        std::f64::consts::PI,
    );
    points.push([x, y + radius]);
    arc(
        &mut points,
        x + radius,
        y + radius,
        std::f64::consts::PI,
        std::f64::consts::PI + std::f64::consts::FRAC_PI_2,
    );
    // 最后一段圆弧的终点就是起点，去掉重复点
    points.pop();
    points
}

/// 圆的轮廓（64 段折线）。
fn circle_contour(cx: f32, cy: f32, radius: f32) -> Contour {
    const SEGMENTS: usize = 64;
    let (cx, cy, radius) = (f64::from(cx), f64::from(cy), f64::from(radius.max(0.0)));
    (0..SEGMENTS)
        .map(|index| {
            let angle = std::f64::consts::TAU * index as f64 / SEGMENTS as f64;
            [cx + radius * angle.cos(), cy + radius * angle.sin()]
        })
        .collect()
}

/// 线段按「细长矩形」算（区域关系用；命中仍按点到线段的距离）。
fn segment_contour(from: (f32, f32), to: (f32, f32), thickness: f32) -> Contour {
    let (x1, y1) = (f64::from(from.0), f64::from(from.1));
    let (x2, y2) = (f64::from(to.0), f64::from(to.1));
    let (dx, dy) = (x2 - x1, y2 - y1);
    let length = (dx * dx + dy * dy).sqrt();
    let half = f64::from(thickness.max(0.1)) * 0.5;
    if length <= f64::EPSILON {
        return circle_contour(from.0, from.1, thickness.max(0.1) * 0.5);
    }
    let (nx, ny) = (-dy / length * half, dx / length * half);
    vec![
        [x1 + nx, y1 + ny],
        [x2 + nx, y2 + ny],
        [x2 - nx, y2 - ny],
        [x1 - nx, y1 - ny],
    ]
}

/// `Vec<Shape>`（布尔运算的结果）→ 扁平轮廓表。
fn flatten(shapes: Vec<PolygonShape>) -> Vec<Contour> {
    shapes.into_iter().flatten().collect()
}

/// 一组轮廓的净面积（外圈正、洞负；i_overlay 的输出方向就是外圈逆时针、洞顺时针）。
fn shapes_area(shapes: &[PolygonShape]) -> f64 {
    let mut total = 0.0;
    for shape in shapes {
        for contour in shape {
            total += signed_area(contour);
        }
    }
    total.abs()
}

/// 鞋带公式：逆时针为正、顺时针为负。
fn signed_area(contour: &Contour) -> f64 {
    if contour.len() < 3 {
        return 0.0;
    }
    let mut sum = 0.0;
    for index in 0..contour.len() {
        let [x1, y1] = contour[index];
        let [x2, y2] = contour[(index + 1) % contour.len()];
        sum += x1 * y2 - x2 * y1;
    }
    sum * 0.5
}

/// 字体槽：与 `cloudime.ui.measure` 的字体名同一套（候选 / 拼音 / 序号 / 译文）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FontSlot {
    /// 候选词字体（缺省）。
    #[default]
    Candidate,

    /// 拼音行字体。
    Pinyin,

    /// 序号字体。
    ItemNumber,

    /// 译文 / 提示那一行的字体。
    Translate,
}

impl FontSlot {
    /// 脚本写的名字 → 字体槽；写别的返回 `None`。
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "candidate" => Some(Self::Candidate),
            "pinyin" => Some(Self::Pinyin),
            "item_number" => Some(Self::ItemNumber),
            "translate" => Some(Self::Translate),
            _ => None,
        }
    }
}

/// 一条路径命令（`tiny_skia::PathBuilder` 那几笔）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PathCommand {
    /// 起一笔。
    MoveTo(f32, f32),

    /// 直线到。
    LineTo(f32, f32),

    /// 二次贝塞尔：控制点 + 终点。
    QuadTo(f32, f32, f32, f32),

    /// 三次贝塞尔：两个控制点 + 终点。
    CubicTo(f32, f32, f32, f32, f32, f32),

    /// 闭合当前子路径。
    Close,
}

/// 自绘面板：容器坐标 + 内部 Render 基础元素 + 子控件。
///
/// `draw` 和 `children` 的坐标都相对面板左上角；`clip = true` 时先画到一块离屏
/// 画布再合成，天然裁在面板矩形内。命中区域由上层 `Document.regions` 提供。
#[derive(Clone)]
pub struct SelfDrawingPanel {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub clip: bool,
    /// 合成离屏画布时的整体不透明度；`255` = 完全不透明。
    pub opacity: u8,
    pub draw: Vec<Element>,
    pub children: Vec<Element>,
    /// 面板局部命中区域；展开到 `Document.regions` 时按面板原点偏移。
    pub regions: Vec<Region>,
}

/// 标题栏窗口图标：在设备像素上直接画矩形，不经过 SVG 等比缩放。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowGlyph {
    Minimize,
    Maximize,
    Restore,
}

/// 滚动偏移的共享句柄：视图层写进 `ListBoxState` / `TextListState`，
/// 文档带着同一份句柄交给窗口壳，壳拖动滚动条 / 滚轮时直接改它。
///
/// `Document` 会从脚本工人线程交给 UI 线程，所以句柄用 `Arc<AtomicU32>`（存 f32 位模式）
/// 而不是 `Rc<Cell>`；读写都是宽松顺序，只需要共享数值，不需要同步先后。
#[derive(Clone, Debug, Default)]
pub struct ScrollHandle {
    value: Arc<AtomicU32>,
}

impl ScrollHandle {
    /// 从初始偏移建一个句柄。
    pub fn new(value: f32) -> Self {
        Self {
            value: Arc::new(AtomicU32::new(value.to_bits())),
        }
    }

    /// 当前偏移（点）。
    pub fn get(&self) -> f32 {
        f32::from_bits(self.value.load(Ordering::Relaxed))
    }

    /// 写入偏移；夹取范围由调用方按内容高度决定。
    pub fn set(&self, value: f32) {
        self.value.store(value.to_bits(), Ordering::Relaxed);
    }
}

/// 文档里一条可以拖动 / 滚动的滚动条。
///
/// 坐标都是**文档坐标**（点），由视图层在 `View::build` 时按列表盒的实际位置算好；
/// 窗口壳只做命中与换算，不知道控件是怎么搭出来的。
#[derive(Clone, Debug)]
pub struct ScrollTarget {
    /// 列表盒的 `region_name`（同一份内容里唯一）。
    pub name: String,

    /// 这条滚动条的方向。
    pub axis: ScrollAxis,

    /// 整个列表盒的矩形（文档坐标）。
    pub area: (f32, f32, f32, f32),

    /// 轨道矩形（文档坐标）。
    pub track: (f32, f32, f32, f32),

    /// 滑块矩形（文档坐标）。
    pub thumb: (f32, f32, f32, f32),

    /// 最大滚动量（点）。
    pub max: f32,

    /// 滚轮一格滚多远（点）。
    pub step: f32,

    /// 滚轮是否走平滑动画（`scrollable_page` 为 true；列表盒 / 编辑框保持即时）。
    pub smooth: bool,

    /// 写回偏移的共享句柄。
    pub handle: ScrollHandle,
}

impl ScrollTarget {
    /// 指针是否落在这个列表盒里。
    pub fn contains(&self, x: f32, y: f32) -> bool {
        inside_rect(self.area, x, y)
    }

    /// 指针是否落在轨道上（滑块或空白都算）。
    pub fn hits_track(&self, x: f32, y: f32) -> bool {
        inside_rect(self.track, x, y)
    }

    /// 按下时抓住的位置：点在滑块上按实际位置，点在轨道空白上按滑块中心，
    /// 这样滑块会跳到指针下而不是整条跳到底。
    pub fn grab(&self, x: f32, y: f32) -> f32 {
        let (thumb_start, _thumb_anchor, pointer) =
            axis_parts(self.axis, self.thumb, self.track, x, y);
        if inside_rect(self.thumb, x, y) {
            pointer - thumb_start
        } else {
            thumb_length(self.axis, self.thumb) * 0.5
        }
    }

    /// 指针在 `(x, y)`、抓住位置为 `grab` 时对应的滚动偏移；夹在 `0..=max`。
    pub fn offset_for(&self, x: f32, y: f32, grab: f32) -> f32 {
        let (track_start, _thumb_start, pointer) =
            axis_parts(self.axis, self.thumb, self.track, x, y);
        let travel =
            (track_length(self.axis, self.track) - thumb_length(self.axis, self.thumb)).max(0.0);
        if travel <= 0.0 {
            return 0.0;
        }
        let ratio = ((pointer - grab - track_start) / travel).clamp(0.0, 1.0);
        ratio * self.max
    }

    /// 滚轮一格后的偏移：`delta` 正数是向上滚（偏移减小）。
    pub fn scroll_by(&self, delta: f32) -> f32 {
        (self.handle.get() - delta * self.step).clamp(0.0, self.max)
    }
}

fn inside_rect(rect: (f32, f32, f32, f32), x: f32, y: f32) -> bool {
    x >= rect.0 && x <= rect.0 + rect.2 && y >= rect.1 && y <= rect.1 + rect.3
}

fn track_length(axis: ScrollAxis, track: (f32, f32, f32, f32)) -> f32 {
    match axis {
        ScrollAxis::Vertical => track.3,
        ScrollAxis::Horizontal => track.2,
    }
}

fn thumb_length(axis: ScrollAxis, thumb: (f32, f32, f32, f32)) -> f32 {
    match axis {
        ScrollAxis::Vertical => thumb.3,
        ScrollAxis::Horizontal => thumb.2,
    }
}

/// 取 `(轨道起点, 滑块起点, 指针位置)`；方向不同只看一个轴。
fn axis_parts(
    axis: ScrollAxis,
    thumb: (f32, f32, f32, f32),
    track: (f32, f32, f32, f32),
    x: f32,
    y: f32,
) -> (f32, f32, f32) {
    match axis {
        ScrollAxis::Vertical => (track.1, thumb.1, y),
        ScrollAxis::Horizontal => (track.0, thumb.0, x),
    }
}

/// 一类元素（坐标 / 尺寸都是**点**）。
#[derive(Clone)]
pub enum Element {
    /// 矩形；`radius > 0` 是圆角矩形，`radius` 超过半边长按半边长算。
    Rect {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        radius: f32,
        color: Color,
    },

    /// 线条：`from` → `to`，粗 `thickness`。
    Line {
        from: (f32, f32),
        to: (f32, f32),
        thickness: f32,
        color: Color,
    },

    /// 圆：圆心 + 半径。
    Circle {
        cx: f32,
        cy: f32,
        radius: f32,
        color: Color,
    },

    /// 一段文字；`(x, y)` 是行框左上角（不是基线），`size` 是字号（点）。
    Text {
        x: f32,
        y: f32,
        text: String,
        size: f32,
        slot: FontSlot,
        /// 覆盖 `slot` 解析出的字族；`None` = 用槽位默认字族。
        family: Option<String>,
        /// 是否启用连字类 OpenType feature。
        ligatures: bool,
        color: Color,
        italic: bool,
    },

    /// 一整行整形后的文字：渲染器重新整形后按字节范围逐个字形选颜色。
    ///
    /// 用于编辑框的选区着色：不在字节边界切分文字，避免破坏连字 / bidi 视觉顺序。
    ShapedText {
        x: f32,
        y: f32,
        text: String,
        size: f32,
        line_height: f32,
        slot: FontSlot,
        family: Option<String>,
        ligatures: bool,
        color: Color,
        /// 字重（100–900）；`400` = 常规。
        weight: u16,
        /// 斜体。
        italic: bool,
        /// 下划线。
        underline: bool,
        /// 删除线。
        strike: bool,
        /// 选中文字的字节范围（相对 `text`）与文字颜色。
        spans: Vec<(Range<usize>, Color)>,
    },

    /// 带完整 `TextStyle` 的文字：内部录制候选窗口时用，保证字族 / 行高 / 删除线 /
    /// 下划线 / gamma 与原绘制完全一致；脚本的 `text` 仍走 [`Element::Text`]。
    StyledText {
        x: f32,
        y: f32,
        text: String,
        size: f32,
        line_height: f32,
        family: Option<String>,
        color: Color,
        italic: bool,
        strike: bool,
        underline: bool,
        weight: u16,
        gamma: f32,
    },

    /// SVG：按自身宽高比等比塞进 `size` 见方的框；`tint` 给 `Some` 时按 alpha 整张染色，
    /// 给 `None` 时保留 SVG 自己的 fill / stroke 颜色（`currentColor` 由源里的 `color` 决定）。
    Svg {
        x: f32,
        y: f32,
        size: f32,
        source: String,
        tint: Option<Color>,
    },

    /// 窗口图标（最小化 / 最大化 / 还原）：按当前 DPI 取整到设备像素后画矩形，不经过 SVG 缩放。
    WindowIcon {
        x: f32,
        y: f32,
        size: f32,
        glyph: WindowGlyph,
        color: Color,
    },

    /// 图像（已经解码好的预乘 RGBA 位图；`Arc` 让同一张图在多份内容里共享，不复制像素）。
    Image {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        image: Arc<Pixmap>,
    },

    /// 路径：按**非零环绕**填充。
    Path {
        commands: Vec<PathCommand>,
        color: Color,
    },

    /// 静态控件：标签（每段可单独着色）。
    Label(Label),

    /// 静态控件：多行文本块（统一颜色、可调行距）。
    TextBlock(TextBlock),

    /// 静态控件：直线 / 矩形 / 圆角矩形 / 圆 / 路径。
    StaticShape(StaticShape),

    /// 静态控件：图像（文件 / 内存句柄在脚本侧解析成位图）。
    StaticImage(StaticImage),

    /// 静态控件：面板容器（背景 + 相对坐标的子控件）。
    Panel(Panel),

    /// 动态控件：扁平 SVG 按钮（背景形状 / 区域 / SVG 三件套，状态由窗口自动切换）。
    FlatSvgButton(FlatSvgButton),

    /// 子页面容器控件：单列列表盒。
    ListBox(crate::control::ListBox),

    /// 动态控件：水平 / 垂直滚动条（背景胶囊 + 滑块胶囊）。
    ScrollBar(ScrollBar),

    /// 自绘面板：内部 Render 基础元素 + 子控件，默认裁剪在面板矩形内。
    TextBox(TextBox),

    TextEdit(TextEdit),

    SelfDrawingPanel(SelfDrawingPanel),
}

/// 元素在内容区里的命中区域（**点**）。
///
/// 早期只有外框（[`HitRect`]），2026-10-17 起按形状算：圆角矩形的四角、圆的边界、
/// 线段的粗细、路径的填充（非零环绕）都抠出来了 —— 只有文字 / 图像 / SVG 仍是外框。
#[derive(Debug, Clone, PartialEq)]
pub enum HitShape {
    /// 直角矩形（文字、图像、SVG 也用它）。
    Rect(HitRect),

    /// 圆角矩形：落在四个角的圆外面就不算命中。
    RoundRect {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        radius: f32,
    },

    /// 圆。
    Circle { cx: f32, cy: f32, radius: f32 },

    /// 线段：到线段的距离不超过半个线宽。
    Segment {
        from: (f32, f32),
        to: (f32, f32),
        thickness: f32,
    },

    /// 路径填充（非零环绕）：`contours` 是扁平化后的闭合轮廓（内容区坐标）。
    Path { contours: Vec<Vec<(f32, f32)>> },
}

impl From<HitRect> for HitShape {
    fn from(rect: HitRect) -> Self {
        Self::Rect(rect)
    }
}

impl HitShape {
    /// 由路径命令造一个**闭合填充**形状（与元素的 `path` 同一套扁平化 + 非零环绕）。
    pub fn from_path(commands: &[PathCommand]) -> Option<Self> {
        let contours = path_contours(commands);
        (!contours.is_empty()).then_some(Self::Path { contours })
    }

    /// 形状的包围盒 `(x, y, width, height)`；路径取所有轮廓点的包围盒。
    pub fn bounds(&self) -> Option<(f32, f32, f32, f32)> {
        match self {
            Self::Rect(rect) => Some((rect.x, rect.y, rect.width, rect.height)),
            Self::RoundRect {
                x,
                y,
                width,
                height,
                ..
            } => Some((*x, *y, *width, *height)),
            Self::Circle { cx, cy, radius } => {
                Some((cx - radius, cy - radius, radius * 2.0, radius * 2.0))
            }
            Self::Segment {
                from,
                to,
                thickness,
            } => {
                let half = thickness * 0.5;
                Some((
                    from.0.min(to.0) - half,
                    from.1.min(to.1) - half,
                    (from.0 - to.0).abs() + thickness,
                    (from.1 - to.1).abs() + thickness,
                ))
            }
            Self::Path { contours } => {
                let mut min_x = f32::MAX;
                let mut min_y = f32::MAX;
                let mut max_x = f32::MIN;
                let mut max_y = f32::MIN;
                for (x, y) in contours.iter().flatten() {
                    min_x = min_x.min(*x);
                    min_y = min_y.min(*y);
                    max_x = max_x.max(*x);
                    max_y = max_y.max(*y);
                }
                (min_x <= max_x).then_some((min_x, min_y, max_x - min_x, max_y - min_y))
            }
        }
    }

    /// 按 `(dx, dy)` 平移一份形状（页面树 / 面板局部区域展开到内容坐标时用）。
    pub fn translated(&self, dx: f32, dy: f32) -> Self {
        match self {
            Self::Rect(rect) => Self::Rect(HitRect::new(
                rect.x + dx,
                rect.y + dy,
                rect.width,
                rect.height,
            )),
            Self::RoundRect {
                x,
                y,
                width,
                height,
                radius,
            } => Self::RoundRect {
                x: x + dx,
                y: y + dy,
                width: *width,
                height: *height,
                radius: *radius,
            },
            Self::Circle { cx, cy, radius } => Self::Circle {
                cx: cx + dx,
                cy: cy + dy,
                radius: *radius,
            },
            Self::Segment {
                from,
                to,
                thickness,
            } => Self::Segment {
                from: (from.0 + dx, from.1 + dy),
                to: (to.0 + dx, to.1 + dy),
                thickness: *thickness,
            },
            Self::Path { contours } => Self::Path {
                contours: contours
                    .iter()
                    .map(|contour| contour.iter().map(|(x, y)| (x + dx, y + dy)).collect())
                    .collect(),
            },
        }
    }

    /// 点是不是落在这块区域里（含边界）。
    pub fn contains(&self, x: f32, y: f32) -> bool {
        match self {
            Self::Rect(rect) => rect.contains(x, y),
            Self::RoundRect {
                x: left,
                y: top,
                width,
                height,
                radius,
            } => round_rect_contains(*left, *top, *width, *height, *radius, x, y),
            Self::Circle { cx, cy, radius } => {
                let (dx, dy) = (x - cx, y - cy);
                dx * dx + dy * dy <= radius * radius
            }
            Self::Segment {
                from,
                to,
                thickness,
            } => segment_distance(*from, *to, x, y) <= thickness * 0.5,
            Self::Path { contours } => winding_number(contours, x, y) != 0,
        }
    }
}

/// 圆角矩形：先落在矩形里，再对四个角做一次圆判定。`radius` 超过半边长按半边长算。
fn round_rect_contains(
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    radius: f32,
    px: f32,
    py: f32,
) -> bool {
    if px < x || px > x + width || py < y || py > y + height {
        return false;
    }
    let radius = radius.clamp(0.0, width.min(height) * 0.5);
    if radius <= 0.0 {
        return true;
    }
    // 落在哪个角的那块正方形里？只有那里才可能出圆
    let cx = if px < x + radius {
        x + radius
    } else if px > x + width - radius {
        x + width - radius
    } else {
        return true;
    };
    let cy = if py < y + radius {
        y + radius
    } else if py > y + height - radius {
        y + height - radius
    } else {
        return true;
    };
    let (dx, dy) = (px - cx, py - cy);
    dx * dx + dy * dy <= radius * radius
}

/// 点到线段的最短距离。
fn segment_distance(from: (f32, f32), to: (f32, f32), x: f32, y: f32) -> f32 {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let length_squared = dx * dx + dy * dy;
    if length_squared <= f32::EPSILON {
        return ((x - from.0).powi(2) + (y - from.1).powi(2)).sqrt();
    }
    let t = (((x - from.0) * dx + (y - from.1) * dy) / length_squared).clamp(0.0, 1.0);
    let (px, py) = (from.0 + t * dx, from.1 + t * dy);
    ((x - px).powi(2) + (y - py).powi(2)).sqrt()
}

/// 非零环绕规则：点被几条轮廓按同一方向绕了几圈（与 tiny-skia 的默认填充一致）。
fn winding_number(contours: &[Vec<(f32, f32)>], x: f32, y: f32) -> i32 {
    let mut winding = 0;
    for contour in contours {
        if contour.len() < 3 {
            continue;
        }
        for index in 0..contour.len() {
            let (x1, y1) = contour[index];
            let (x2, y2) = contour[(index + 1) % contour.len()];
            let side = (x2 - x1) * (y - y1) - (x - x1) * (y2 - y1);
            if y1 <= y {
                if y2 > y && side > 0.0 {
                    winding += 1;
                }
            } else if y2 <= y && side < 0.0 {
                winding -= 1;
            }
        }
    }
    winding
}

/// 把路径命令**扁平化**成闭合轮廓（内容区坐标，点）：二次 / 三次贝塞尔按 `TOLERANCE` 递归细分。
///
/// 命中测试用非零环绕判定填充，与渲染时的 `fill_path` 同一套规则。开放子路径按「填充分会
/// 隐式闭合」处理（首尾相连）。
pub(crate) fn path_contours(commands: &[PathCommand]) -> Vec<Vec<(f32, f32)>> {
    /// 扁平化误差（点）：小于半个像素，肉眼与命中都看不出差别。
    const TOLERANCE: f32 = 0.25;

    let mut contours: Vec<Vec<(f32, f32)>> = Vec::new();
    let mut current: Vec<(f32, f32)> = Vec::new();
    let mut cursor = (0.0_f32, 0.0_f32);
    let mut start = cursor;
    let flush = |current: &mut Vec<(f32, f32)>, contours: &mut Vec<Vec<(f32, f32)>>| {
        if current.len() >= 2 {
            contours.push(std::mem::take(current));
        } else {
            current.clear();
        }
    };
    for command in commands {
        match *command {
            PathCommand::MoveTo(x, y) => {
                flush(&mut current, &mut contours);
                cursor = (x, y);
                start = cursor;
                current.push(cursor);
            }
            PathCommand::LineTo(x, y) => {
                cursor = (x, y);
                current.push(cursor);
            }
            PathCommand::QuadTo(cx, cy, x, y) => {
                flatten_quad(cursor, (cx, cy), (x, y), 0, &mut current, TOLERANCE);
                cursor = (x, y);
            }
            PathCommand::CubicTo(cx1, cy1, cx2, cy2, x, y) => {
                flatten_cubic(
                    cursor,
                    (cx1, cy1),
                    (cx2, cy2),
                    (x, y),
                    0,
                    &mut current,
                    TOLERANCE,
                );
                cursor = (x, y);
            }
            PathCommand::Close => {
                flush(&mut current, &mut contours);
                // 闭合之后再画线从子路径起点算：tiny-skia 也是这个语义
                cursor = start;
                current.push(cursor);
            }
        }
    }
    flush(&mut current, &mut contours);
    contours
}

/// 递归细分的深度上限：极端控制点也不会把栈打穿。
const MAX_FLATTEN_DEPTH: u8 = 10;

fn flatten_quad(
    from: (f32, f32),
    control: (f32, f32),
    to: (f32, f32),
    depth: u8,
    out: &mut Vec<(f32, f32)>,
    tolerance: f32,
) {
    if depth >= MAX_FLATTEN_DEPTH || quad_is_flat(from, control, to, tolerance) {
        out.push(to);
        return;
    }
    let mid = midpoint(from, control);
    let mid2 = midpoint(control, to);
    let center = midpoint(mid, mid2);
    flatten_quad(from, mid, center, depth + 1, out, tolerance);
    flatten_quad(center, mid2, to, depth + 1, out, tolerance);
}

fn flatten_cubic(
    from: (f32, f32),
    control1: (f32, f32),
    control2: (f32, f32),
    to: (f32, f32),
    depth: u8,
    out: &mut Vec<(f32, f32)>,
    tolerance: f32,
) {
    if depth >= MAX_FLATTEN_DEPTH || cubic_is_flat(from, control1, control2, to, tolerance) {
        out.push(to);
        return;
    }
    let p01 = midpoint(from, control1);
    let p12 = midpoint(control1, control2);
    let p23 = midpoint(control2, to);
    let p012 = midpoint(p01, p12);
    let p123 = midpoint(p12, p23);
    let center = midpoint(p012, p123);
    flatten_cubic(from, p01, p012, center, depth + 1, out, tolerance);
    flatten_cubic(center, p123, p23, to, depth + 1, out, tolerance);
}

fn midpoint(a: (f32, f32), b: (f32, f32)) -> (f32, f32) {
    ((a.0 + b.0) * 0.5, (a.1 + b.1) * 0.5)
}

/// 控制点到弦的距离够近就算平了（二次贝塞尔）。
fn quad_is_flat(from: (f32, f32), control: (f32, f32), to: (f32, f32), tolerance: f32) -> bool {
    segment_distance(from, to, control.0, control.1) <= tolerance
}

/// 两个控制点到弦的距离都够近就算平了（三次贝塞尔）。
fn cubic_is_flat(
    from: (f32, f32),
    control1: (f32, f32),
    control2: (f32, f32),
    to: (f32, f32),
    tolerance: f32,
) -> bool {
    segment_distance(from, to, control1.0, control1.1) <= tolerance
        && segment_distance(from, to, control2.0, control2.1) <= tolerance
}

/// 元素在内容区里的包围盒（**点**）：文字 / 图像 / SVG 的命中区域用它（这些不抠形状）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HitRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl HitRect {
    /// 由左上角与尺寸造一个；尺寸非正也算一个零面积的框（命中不到）。
    pub fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// 点是不是落在框里（含边界）。
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x <= self.x + self.width && y >= self.y && y <= self.y + self.height
    }
}

/// 把路径命令换成 tiny-skia 的路径：坐标乘 `scale` 换成像素，再整体加 `offset`（阴影留白）。
/// 空路径 / 画不出来返回 `None`。
pub(crate) fn build_path(
    commands: &[PathCommand],
    scale: f32,
    offset_x: f32,
    offset_y: f32,
) -> Option<tiny_skia::Path> {
    let mut builder = PathBuilder::new();
    let px = |value: f32| offset_x + value * scale;
    let py = |value: f32| offset_y + value * scale;
    for command in commands {
        match *command {
            PathCommand::MoveTo(x, y) => builder.move_to(px(x), py(y)),
            PathCommand::LineTo(x, y) => builder.line_to(px(x), py(y)),
            PathCommand::QuadTo(cx, cy, x, y) => builder.quad_to(px(cx), py(cy), px(x), py(y)),
            PathCommand::CubicTo(cx1, cy1, cx2, cy2, x, y) => {
                builder.cubic_to(px(cx1), py(cy1), px(cx2), py(cy2), px(x), py(y));
            }
            PathCommand::Close => builder.close(),
        }
    }
    builder.finish()
}

/// 主题里的四项字体 → 字族名（`None` = 系统界面字体）。字号由脚本给，行高按 [`FontSpec::with_size`] 算。
pub(crate) fn family_for(theme: &crate::theme::Theme, slot: FontSlot) -> Option<&String> {
    match slot {
        FontSlot::Candidate => theme.text_family.as_ref(),
        FontSlot::Pinyin => theme.pinyin_family.as_ref(),
        FontSlot::ItemNumber => theme.index_family.as_ref(),
        FontSlot::Translate => theme.translate_family.as_ref(),
    }
}

/// 手写 `Debug`：图像只报尺寸，不把整块像素倒出来（日志 / 测试里看着舒服）。
impl std::fmt::Debug for Element {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rect {
                x,
                y,
                width,
                height,
                radius,
                color,
            } => f
                .debug_struct("Rect")
                .field("x", x)
                .field("y", y)
                .field("width", width)
                .field("height", height)
                .field("radius", radius)
                .field("color", color)
                .finish(),
            Self::Line {
                from,
                to,
                thickness,
                color,
            } => f
                .debug_struct("Line")
                .field("from", from)
                .field("to", to)
                .field("thickness", thickness)
                .field("color", color)
                .finish(),
            Self::Circle {
                cx,
                cy,
                radius,
                color,
            } => f
                .debug_struct("Circle")
                .field("cx", cx)
                .field("cy", cy)
                .field("radius", radius)
                .field("color", color)
                .finish(),
            Self::Text {
                x,
                y,
                text,
                size,
                slot,
                color,
                italic,
                ..
            } => f
                .debug_struct("Text")
                .field("x", x)
                .field("y", y)
                .field("text", text)
                .field("size", size)
                .field("slot", slot)
                .field("color", color)
                .field("italic", italic)
                .finish(),
            Self::ShapedText {
                x,
                y,
                text,
                size,
                line_height,
                slot,
                family,
                ligatures,
                color,
                weight,
                italic,
                underline,
                strike,
                spans,
            } => f
                .debug_struct("ShapedText")
                .field("x", x)
                .field("y", y)
                .field("text", text)
                .field("size", size)
                .field("line_height", line_height)
                .field("slot", slot)
                .field("family", family)
                .field("ligatures", ligatures)
                .field("color", color)
                .field("weight", weight)
                .field("italic", italic)
                .field("underline", underline)
                .field("strike", strike)
                .field("spans", spans)
                .finish(),
            Self::StyledText {
                x,
                y,
                text,
                size,
                family,
                color,
                italic,
                strike,
                underline,
                weight,
                ..
            } => f
                .debug_struct("StyledText")
                .field("x", x)
                .field("y", y)
                .field("text", text)
                .field("size", size)
                .field("family", family)
                .field("color", color)
                .field("italic", italic)
                .field("strike", strike)
                .field("underline", underline)
                .field("weight", weight)
                .finish(),
            Self::Svg {
                x,
                y,
                size,
                source,
                tint,
            } => f
                .debug_struct("Svg")
                .field("x", x)
                .field("y", y)
                .field("size", size)
                .field("source_len", &source.len())
                .field("tint", tint)
                .finish(),
            Self::WindowIcon {
                x,
                y,
                size,
                glyph,
                color,
            } => f
                .debug_struct("WindowIcon")
                .field("x", x)
                .field("y", y)
                .field("size", size)
                .field("glyph", glyph)
                .field("color", color)
                .finish(),
            Self::Image {
                x,
                y,
                width,
                height,
                image,
            } => f
                .debug_struct("Image")
                .field("x", x)
                .field("y", y)
                .field("width", width)
                .field("height", height)
                .field("pixels", &(image.width(), image.height()))
                .finish(),
            Self::Path { commands, color } => f
                .debug_struct("Path")
                .field("commands", &commands.len())
                .field("color", color)
                .finish(),
            Self::Label(label) => f
                .debug_struct("Label")
                .field("runs", &label.runs.len())
                .finish(),
            Self::TextBlock(text) => f
                .debug_struct("TextBlock")
                .field("chars", &text.text.chars().count())
                .finish(),
            Self::StaticShape(_) => f.write_str("StaticShape"),
            Self::StaticImage(image) => f
                .debug_struct("StaticImage")
                .field("pixels", &(image.image.width(), image.image.height()))
                .finish(),
            Self::Panel(panel) => f
                .debug_struct("Panel")
                .field("children", &panel.children.len())
                .finish(),
            Self::FlatSvgButton(button) => f
                .debug_struct("FlatSvgButton")
                .field("state", &button.state)
                .field("enabled", &button.enabled)
                .field("text", &button.text.as_ref().map(|text| text.text.as_str()))
                .finish(),
            Self::ListBox(list) => f
                .debug_struct("ListBox")
                .field("rows", &list.rows.len())
                .field("scroll_offset", &list.scroll_offset)
                .finish(),
            Self::ScrollBar(bar) => f
                .debug_struct("ScrollBar")
                .field("axis", &bar.axis)
                .field("value", &bar.value)
                .field("min", &bar.min)
                .field("max", &bar.max)
                .finish(),
            Self::TextBox(edit) => f.debug_struct("TextBox").field("text", &edit.text).finish(),
            Self::TextEdit(edit) => f
                .debug_struct("TextEdit")
                .field("text", &edit.text)
                .finish(),
            Self::SelfDrawingPanel(panel) => f
                .debug_struct("SelfDrawingPanel")
                .field("draw", &panel.draw.len())
                .field("children", &panel.children.len())
                .field("clip", &panel.clip)
                .finish(),
        }
    }
}

/// 手写 `Debug`：只报尺寸与元素个数。
impl std::fmt::Debug for Document {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Document")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("elements", &self.elements.len())
            .field("regions", &self.regions.len())
            .field("control_names", &self.control_names.len())
            .field("instances", &self.instances.len())
            .field("scroll_targets", &self.scroll_targets.len())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 滚动目标能把指针位置换算成偏移，抓住滑块与点轨道空白的语义不同。
    #[test]
    fn scroll_target_maps_pointer_to_offset() {
        let handle = ScrollHandle::new(0.0);
        let target = ScrollTarget {
            name: "log".to_owned(),
            axis: ScrollAxis::Vertical,
            area: (10.0, 20.0, 100.0, 60.0),
            track: (84.0, 24.0, 8.0, 52.0),
            thumb: (84.0, 24.0, 8.0, 13.0),
            max: 340.0,
            step: 26.0,
            smooth: false,
            handle: handle.clone(),
        };

        assert!(target.contains(50.0, 50.0));
        assert!(!target.contains(5.0, 50.0));
        assert!(target.hits_track(88.0, 70.0));
        assert!(!target.hits_track(50.0, 50.0), "内容区不算轨道");

        // 按在滑块上，抓住的是滑块里的相对位置。
        assert!((target.grab(88.0, 28.0) - 4.0).abs() < 0.01);
        // 按在轨道空白上，滑块中心对到指针。
        assert!((target.grab(88.0, 70.0) - 6.5).abs() < 0.01);

        let grab = target.grab(88.0, 50.0);
        let offset = target.offset_for(88.0, 50.0, grab);
        assert!((offset - 170.0).abs() < 1.0, "{offset}");
        assert!(
            (target.offset_for(88.0, f32::MAX, grab) - target.max).abs() < 0.01,
            "超出轨道夹到最大偏移"
        );

        // 滚轮一格：向上滚偏移减小，向下滚增大，都夹在范围里。
        handle.set(100.0);
        assert!((target.scroll_by(1.0) - 74.0).abs() < 0.01);
        assert!((target.scroll_by(-1.0) - 126.0).abs() < 0.01);
        handle.set(0.0);
        assert_eq!(target.scroll_by(1.0), 0.0);
        handle.set(target.max);
        assert!((target.scroll_by(-1.0) - target.max).abs() < 0.01);
    }

    /// 圆角矩形：四个角切掉的那块不算命中，边与中间算。
    #[test]
    fn the_round_rect_cuts_its_corners_out() {
        let shape = HitShape::RoundRect {
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 50.0,
            radius: 10.0,
        };
        assert!(shape.contains(1.0, 25.0), "左边中部");
        assert!(shape.contains(50.0, 50.0), "底边中部");
        assert!(shape.contains(50.0, 25.0), "正中间");
        assert!(!shape.contains(0.5, 0.5), "左上角在圆外");
        assert!(!shape.contains(99.5, 49.5), "右下角在圆外");
        assert!(shape.contains(10.0, 10.0), "圆心那一点算命中");
        assert!(!shape.contains(-1.0, 25.0), "矩形外");
    }

    /// 圆不是它的外框：四个角的空白点不着。
    #[test]
    fn a_circle_is_not_its_bounding_box() {
        let shape = HitShape::Circle {
            cx: 50.0,
            cy: 50.0,
            radius: 20.0,
        };
        assert!(shape.contains(50.0, 50.0));
        assert!(shape.contains(69.0, 50.0));
        assert!(!shape.contains(31.0, 31.0), "外框的角落");
        assert!(!shape.contains(50.0, 71.0));
    }

    /// 线段按粗细算：贴着线的点命中，离开半个线宽就不算。
    #[test]
    fn a_line_hits_within_half_its_thickness() {
        let shape = HitShape::Segment {
            from: (0.0, 0.0),
            to: (100.0, 0.0),
            thickness: 4.0,
        };
        assert!(shape.contains(50.0, 1.5));
        assert!(shape.contains(50.0, -1.9));
        assert!(!shape.contains(50.0, 2.5));
        assert!(!shape.contains(103.0, 0.0), "线段两端之外（超过半个线宽）");
    }

    /// 路径按**非零环绕**判填充：外圈顺时针、内圈逆时针 → 中间的洞点不着。
    #[test]
    fn a_path_fills_with_the_nonzero_rule_and_keeps_holes() {
        let commands = vec![
            PathCommand::MoveTo(0.0, 0.0),
            PathCommand::LineTo(100.0, 0.0),
            PathCommand::LineTo(100.0, 100.0),
            PathCommand::LineTo(0.0, 100.0),
            PathCommand::Close,
            PathCommand::MoveTo(25.0, 25.0),
            PathCommand::LineTo(25.0, 75.0),
            PathCommand::LineTo(75.0, 75.0),
            PathCommand::LineTo(75.0, 25.0),
            PathCommand::Close,
        ];
        let shape = HitShape::Path {
            contours: path_contours(&commands),
        };
        assert!(shape.contains(10.0, 50.0), "外圈与内圈之间");
        assert!(!shape.contains(50.0, 50.0), "洞的中间");
        assert!(!shape.contains(120.0, 50.0), "路径外");
    }

    /// 曲线按扁平化算：二次贝塞尔的拱形里算命中、拱外不算。
    #[test]
    fn a_curved_path_is_flattened_for_the_hit_test() {
        let commands = vec![
            PathCommand::MoveTo(0.0, 0.0),
            PathCommand::QuadTo(50.0, 100.0, 100.0, 0.0),
            PathCommand::Close,
        ];
        let shape = HitShape::Path {
            contours: path_contours(&commands),
        };
        assert!(shape.contains(50.0, 20.0), "拱形里面");
        assert!(!shape.contains(50.0, 60.0), "拱形外面（曲线下方）");
    }

    /// 区域的合并（并集）与剪除（差集）：与「绿框并蓝框」「红框减黑框」的几何结果一致。
    #[test]
    fn combining_and_pruning_change_the_hit_area() {
        let rect = |x, y, width, height| HitShape::Rect(HitRect::new(x, y, width, height));

        // 合并：绿框 ∪ 蓝框（蓝框在右下，重叠一块）
        let mut union = Region::new("union", rect(0.0, 0.0, 100.0, 100.0), true);
        union.combine(rect(50.0, 50.0, 100.0, 100.0));
        assert!(union.contains(25.0, 25.0), "绿框里");
        assert!(union.contains(60.0, 60.0), "重叠那块");
        assert!(union.contains(120.0, 60.0), "蓝框露出来的那一块");
        assert!(union.contains(60.0, 120.0), "蓝框下面那块");
        assert!(!union.contains(120.0, 25.0), "两个框都没盖住");
        assert!(!union.contains(160.0, 160.0));

        // 剪除：红框 − 黑框（黑框压在右下角）
        let mut cut = Region::new("cut", rect(0.0, 0.0, 100.0, 100.0), true);
        cut.prune(rect(50.0, 50.0, 50.0, 50.0));
        assert!(cut.contains(25.0, 25.0));
        assert!(cut.contains(80.0, 25.0), "黑框上边还在");
        assert!(!cut.contains(80.0, 80.0), "挖掉的角");
        assert!(!cut.contains(120.0, 25.0));

        // 剪除优先于合并：合并进来的那块也能挖掉
        let mut both = Region::new("both", rect(0.0, 0.0, 100.0, 100.0), true);
        both.combine(rect(100.0, 0.0, 50.0, 50.0));
        both.prune(rect(120.0, 10.0, 10.0, 10.0));
        assert!(both.contains(140.0, 40.0), "合并进来的");
        assert!(!both.contains(125.0, 15.0), "合并之后又挖掉");
    }

    /// 两个区域的关系：相离 / 相交 / 内含 / 重合；只贴边算相离。
    #[test]
    fn region_relations_cover_the_four_cases() {
        let rect = |x, y, width, height| {
            Region::new("r", HitShape::Rect(HitRect::new(x, y, width, height)), true)
        };
        let a = rect(0.0, 0.0, 100.0, 100.0);

        // 重合
        let same = rect(0.0, 0.0, 100.0, 100.0);
        assert!(a.contains_region(&same) && same.contains_region(&a));
        assert!(a.intersects(&same));

        // 内含（大包小）
        let inner = rect(20.0, 20.0, 40.0, 40.0);
        assert!(a.contains_region(&inner));
        assert!(!inner.contains_region(&a));
        assert!(a.intersects(&inner));

        // 相交（部分重叠）
        let overlap = rect(80.0, 80.0, 50.0, 50.0);
        assert!(!a.contains_region(&overlap));
        assert!(!overlap.contains_region(&a));
        assert!(a.intersects(&overlap));

        // 相离
        let far = rect(200.0, 200.0, 20.0, 20.0);
        assert!(!a.contains_region(&far));
        assert!(!a.intersects(&far));

        // 只贴边：不算相交（没有面积重叠），也不算内含
        let touching = rect(100.0, 0.0, 50.0, 50.0);
        assert!(!a.intersects(&touching));
        assert!(!a.contains_region(&touching));
    }

    /// 静态标签 / 文本块可以按控件名更新文字；颜色和静态属性不变。
    #[test]
    fn static_text_content_updates_by_control_name() {
        let mut document = Document {
            width: 100.0,
            height: 60.0,
            elements: vec![
                Element::Label(Label {
                    x: 4.0,
                    y: 4.0,
                    size: 12.0,
                    slot: FontSlot::Candidate,
                    runs: vec![crate::control::LabelRun {
                        text: "旧".to_owned(),
                        color: Color::rgb(1, 2, 3),
                    }],
                }),
                Element::TextBlock(TextBlock {
                    x: 4.0,
                    y: 24.0,
                    size: 12.0,
                    slot: FontSlot::ItemNumber,
                    family: None,
                    weight: 400,
                    italic: false,
                    line_spacing: 2.0,
                    color: Color::rgb(4, 5, 6),
                    text: "旧块".to_owned(),
                    width: 0.0,
                    auto_text_wrapping: false,
                    max_lines: 0,
                    ellipsis: true,
                }),
            ],
            regions: Vec::new(),
            control_names: vec![
                ControlName {
                    name: "hint".to_owned(),
                    path: vec![0],
                },
                ControlName {
                    name: "note".to_owned(),
                    path: vec![1],
                },
            ],
            instances: Default::default(),
            scroll_targets: Vec::new(),
            animating: false,
        };
        assert!(document.update_static_content(
            "hint",
            StaticTextContent::Runs(vec![
                crate::control::LabelRun {
                    text: "新".to_owned(),
                    color: Color::rgb(7, 8, 9),
                },
                crate::control::LabelRun {
                    text: "提示".to_owned(),
                    color: Color::rgb(10, 11, 12),
                },
            ])
        ));
        assert!(document.update_static_content("note", StaticTextContent::Text("新块".to_owned())));
        let Some(Element::Label(label)) = document.element_at_path(&[0]) else {
            panic!("不是 label");
        };
        assert_eq!(label.runs.len(), 2);
        assert_eq!(label.runs[0].text, "新");
        assert_eq!(label.runs[0].color, Color::rgb(7, 8, 9));
        assert_eq!(label.runs[1].text, "提示");
        assert_eq!(label.runs[1].color, Color::rgb(10, 11, 12));
        let Some(Element::TextBlock(block)) = document.element_at_path(&[1]) else {
            panic!("不是 text_block");
        };
        assert_eq!(block.text, "新块");
        assert!(
            !document.update_static_content("missing", StaticTextContent::Text("x".to_owned()))
        );
        assert!(
            !document.update_static_content("hint", StaticTextContent::Text("错误类型".to_owned()))
        );
    }

    /// 圆 / 圆角 / 带洞的区域也能判关系（多边形近似）。
    #[test]
    fn region_relations_work_with_circles_and_holes() {
        let circle = |cx, cy, radius| Region::new("c", HitShape::Circle { cx, cy, radius }, true);
        let big = circle(50.0, 50.0, 40.0);
        let small = circle(50.0, 50.0, 10.0);
        assert!(big.contains_region(&small));
        assert!(big.intersects(&small));
        let next = circle(85.0, 50.0, 10.0);
        assert!(big.intersects(&next), "两个圆部分重叠");
        assert!(!big.contains_region(&next));

        // 挖了洞的区域：洞里的小块与它相离，环上的小块与它相交
        let mut ring = Region::new(
            "ring",
            HitShape::Rect(HitRect::new(0.0, 0.0, 100.0, 100.0)),
            true,
        );
        ring.prune(HitShape::Rect(HitRect::new(25.0, 25.0, 50.0, 50.0)));
        let in_hole = Region::new(
            "hole",
            HitShape::Rect(HitRect::new(40.0, 40.0, 10.0, 10.0)),
            true,
        );
        assert!(!ring.intersects(&in_hole), "洞里的块不碰环");
        assert!(!ring.contains_region(&in_hole));
        let on_ring = Region::new(
            "edge",
            HitShape::Rect(HitRect::new(10.0, 10.0, 10.0, 10.0)),
            true,
        );
        assert!(ring.intersects(&on_ring));
        assert!(ring.contains_region(&on_ring));
    }
}
