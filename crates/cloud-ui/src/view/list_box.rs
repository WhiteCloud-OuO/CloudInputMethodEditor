//! 单列列表盒（子页面容器）：`View` 里的行模型与渲染参数。
//!
//! 行内容由这里转成 [`cloud_ui_render::Element`]，选中 / 悬停各带一份样式；
//! 行滚动、命中与滚动条仍由渲染器的 `Element::ListBox` 负责。
//! 可点击的行把 `action` 名字写进 [`cloud_ui_render::Document::regions`]，
//! 应用收到的是 `AppEvent::RegionClicked(action)`。
//!
//! `list_box.subpage` 行模板只允许静态节点；按钮 / 开关等动态控件由
//! `app_layout` 在解析期拒绝，行内交互请改用 `table` 或固定行 + `scrollable_page`。

use cloud_ui_render::{
    CONTROL_RADIUS, Color, Element, FontSlot, HitRect, HitShape, ListBox, ListBoxAlign,
    ListBoxCheckbox, ListBoxRow, ROW_RADIUS, Region, RowBackground, ScrollHandle,
};

use super::View;

/// 列表盒里的一行。
#[derive(Debug, Clone)]
pub struct ListItem {
    /// 主文字。
    pub title: String,

    /// 右侧次要文字；`None` = 只有标题。
    pub detail: Option<String>,

    /// 点击这一行时 `AppEvent::RegionClicked` 里的名字；`None` = 不可点击。
    pub action: Option<String>,
}

impl ListItem {
    /// 只有标题的一行；不带点击。
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            detail: None,
            action: None,
        }
    }

    /// 带右侧说明文字。
    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// 点击这一行派 `RegionClicked(action)`。
    pub fn action(mut self, action: impl Into<String>) -> Self {
        self.action = Some(action.into());
        self
    }
}

/// 内容区与边框之间的缺省间隙；`scrollable_page` 的客户区间隙也用它。
pub(super) const DEFAULT_CONTENT_GAP: f32 = 4.0;

/// 列表盒的绘制参数（点）。
#[derive(Debug, Clone, Copy)]
pub struct ListBoxStyle {
    /// 视口高度；`max_visible_items` 为 0 时直接用它。
    pub height: f32,

    /// 最多显示多少项；`0`（缺省）沿用 `height`，非 0 时按 `min(行数, 这个值)` 算高度。
    pub max_visible_items: usize,

    /// 每行高度。
    pub row_height: f32,

    /// 行与行之间的空隙。
    pub gap: f32,

    /// 可见行不够填满视口时，把剩余高度平均进行间隙，保证每行完整显示（缺省 true）。
    pub auto_item_gap_averaging: bool,

    pub radius: f32,
    pub background: Color,
    pub border: Color,
    /// 边框宽度（物理像素，正数至少 1px，不随 DPI 缩放）。
    pub border_width: f32,

    /// 边框内侧到内容区的间隙。
    pub content_gap: f32,

    /// 行内文字左右留白。
    pub padding_x: f32,

    /// 行悬停 / 选中底色的圆角。
    pub row_radius: f32,

    /// 复选模式左侧复选框的边长。
    pub checkbox_size: f32,

    /// 复选框到行内容左边缘的距离。
    pub checkbox_left: f32,

    /// 复选框与行内容之间的间距。
    pub checkbox_gap: f32,

    pub size: f32,
    pub muted_size: f32,
    pub font: FontSlot,
    pub text: Color,
    pub muted: Color,
    pub selection: Color,
    pub selection_text: Color,
    pub hover: Color,
}

impl Default for ListBoxStyle {
    fn default() -> Self {
        Self {
            height: 200.0,
            max_visible_items: 0,
            row_height: 30.0,
            gap: 2.0,
            auto_item_gap_averaging: true,
            radius: CONTROL_RADIUS,
            background: Color::rgb(30, 30, 38),
            border: Color::rgb(58, 58, 70),
            border_width: 1.0,
            content_gap: DEFAULT_CONTENT_GAP,
            padding_x: 10.0,
            row_radius: ROW_RADIUS,
            checkbox_size: 16.0,
            checkbox_left: 4.0,
            checkbox_gap: 8.0,
            size: 14.0,
            muted_size: 12.0,
            font: FontSlot::Candidate,
            text: Color::rgb(236, 236, 242),
            muted: Color::rgb(150, 150, 162),
            selection: Color::rgb(48, 108, 220),
            selection_text: Color::rgb(255, 255, 255),
            hover: Color::rgb(45, 45, 56),
        }
    }
}

impl ListBoxStyle {
    /// 固定视口高度的快捷构造。
    pub fn with_height(height: f32) -> Self {
        Self {
            height,
            ..Self::default()
        }
    }

    /// 每行（含空隙）占的高度。
    pub fn row_stride(&self) -> f32 {
        self.row_height.max(1.0) + self.gap.max(0.0)
    }

    /// `rows` 行的内容总高度。
    pub fn content_height(&self, rows: usize) -> f32 {
        rows as f32 * self.row_stride()
    }

    /// 内容区可视高度（除掉边框与内间隙）。
    pub fn viewport_height(&self) -> f32 {
        (self.height - (self.border_width.max(0.0) + self.content_gap.max(0.0)) * 2.0).max(0.0)
    }

    /// `rows` 行时滚轮最多能滚多远。
    pub fn max_scroll(&self, rows: usize) -> f32 {
        (self.content_height(rows) - self.viewport_height()).max(0.0)
    }

    /// `max_visible_items` 生效时按行数算出的视口高度；为 0 时沿用 `height`。
    pub fn height_for_rows(&self, rows: usize) -> f32 {
        if self.max_visible_items == 0 {
            return self.height;
        }
        let shown = rows.min(self.max_visible_items);
        shown as f32 * self.row_stride()
            + (self.border_width.max(0.0) + self.content_gap.max(0.0)) * 2.0
    }

    /// 行高不固定（`list_box.subpage` 行模板）时按前几行的高度算视口高度。
    pub fn height_for_row_heights(&self, heights: impl Iterator<Item = f32>) -> f32 {
        if self.max_visible_items == 0 {
            return self.height;
        }
        let mut content = 0.0;
        for (index, height) in heights.take(self.max_visible_items).enumerate() {
            if index > 0 {
                content += self.gap.max(0.0);
            }
            content += height.max(1.0);
        }
        content + (self.border_width.max(0.0) + self.content_gap.max(0.0)) * 2.0
    }
}

/// 列表盒的每帧状态。
///
/// 两个滚动偏移都是 [`ScrollHandle`]：建一次、跨帧持有，每帧把 `clone()` 传给
/// [`View::list_box`]。窗口壳拖动滚动条 / 滚轮时直接写句柄，应用不用自己接鼠标。
#[derive(Debug, Clone, Default)]
pub struct ListBoxState {
    /// 选中行（0 起）；单选模式最多一个，复选模式可以有多个。
    pub selected: Vec<usize>,

    /// 是否复选：点击行切换该行，而不是替换整组选择。
    pub multiple: bool,

    /// 滚动偏移句柄（点）；超出内容范围时由 `build` 夹紧。
    pub scroll: ScrollHandle,

    /// 水平滚动偏移句柄（点）；行内容超宽时出现底部水平滚动条。
    pub h_scroll: ScrollHandle,
}

/// 预先排版好的行内容：`list_box.subpage` 行模板用。
#[derive(Debug, Clone)]
pub(crate) struct PrebuiltRow {
    pub elements: Vec<Element>,
    pub height: f32,
    pub action: Option<String>,
}

pub(super) struct ListBoxInput<'a> {
    pub name: &'a str,
    pub items: &'a [ListItem],
    pub style: ListBoxStyle,
    pub prebuilt: Option<&'a [PrebuiltRow]>,
}

/// 量宽：列表盒横向铺满父容器，高度固定。
pub(super) fn measure(
    style: &ListBoxStyle,
    constraints: cloud_ui_core::Constraints,
) -> cloud_ui_core::Size {
    cloud_ui_core::Size::new(
        constraints.max_width,
        style.height.min(constraints.max_height),
    )
}

/// 把列表盒写进 document。
#[allow(clippy::too_many_arguments)]
pub(super) fn build<F>(
    elements: &mut Vec<Element>,
    regions: &mut Vec<Region>,
    rect: cloud_ui_core::Rect,
    drawn: (f32, f32),
    clip: Option<cloud_ui_core::Rect>,
    input: ListBoxInput<'_>,
    pointer: Option<(f32, f32)>,
    state: ListBoxState,
    measure: &mut F,
) where
    F: FnMut(&str, FontSlot, f32) -> (f32, f32),
{
    let style = input.style;
    let edge = style.border_width.max(0.0);
    let gap = style.content_gap.max(0.0);
    let viewport = (rect.height - (edge + gap) * 2.0).max(0.0);
    let stride = style.row_height.max(1.0) + style.gap.max(0.0);
    let row_count = input.prebuilt.map_or(input.items.len(), |rows| rows.len());
    let content_height = match input.prebuilt {
        Some(rows) => {
            let heights: f32 = rows.iter().map(|row| row.height).sum();
            heights + style.gap.max(0.0) * rows.len().saturating_sub(1) as f32
        }
        None => row_count as f32 * stride,
    };
    let scrollbar = content_height > viewport + 0.01;
    let checkbox = state.multiple.then_some(ListBoxCheckbox {
        left: style.checkbox_left.max(0.0),
        size: style.checkbox_size.max(1.0),
        gap: style.checkbox_gap.max(0.0),
        radius: (style.checkbox_size * 0.22).clamp(2.0, 6.0),
        border_width: 1.0,
        border: style.muted,
        background: style.background,
        fill: style.selection,
        check: style.selection_text,
    });
    let checkbox_slot = checkbox.map_or(0.0, ListBoxCheckbox::slot);
    let available =
        (rect.width - (edge + gap) * 2.0 - if scrollbar { 12.0 } else { 0.0 } - checkbox_slot)
            .max(1.0);

    // 行内容超宽时给底部水平滚动条：宽度按标题 + 右侧说明 + 左右留白量一遍。
    let mut content_width: f32 = 0.0;
    if input.prebuilt.is_none() {
        for item in input.items {
            let (title_width, _) = measure(&item.title, style.font, style.size);
            let detail_width = item.detail.as_deref().map_or(0.0, |detail| {
                measure(detail, style.font, style.muted_size).0
            });
            let width = style.padding_x * 2.0
                + title_width
                + if detail_width > 0.0 {
                    16.0 + detail_width
                } else {
                    0.0
                };
            content_width = content_width.max(width);
        }
    }
    let row_width = available.max(content_width);

    let selected: Vec<usize> = state
        .selected
        .iter()
        .copied()
        .filter(|index| *index < row_count)
        .collect();
    let scroll_offset = state.scroll.get();

    let mut rows = Vec::with_capacity(row_count);
    if let Some(prebuilt) = input.prebuilt {
        let mut top = 0.0_f32;
        for (index, row) in prebuilt.iter().enumerate() {
            let is_selected = selected.contains(&index);
            let checkbox_progress = if state.multiple {
                super::check_progress(&format!("{}#{index}/checkbox", input.name), is_selected)
            } else {
                0.0
            };
            rows.push(ListBoxRow {
                index,
                top,
                height: row.height.max(1.0),
                width: row_width,
                key: None,
                elements: row.elements.clone(),
                selected_elements: Vec::new(),
                hovered_elements: row.elements.clone(),
                selected: is_selected,
                checkbox_progress,
                hits: Vec::new(),
                background: None,
                selected_background: if state.multiple {
                    None
                } else {
                    Some(RowBackground {
                        color: style.selection,
                        radius: style.row_radius,
                    })
                },
                hovered_background: Some(RowBackground {
                    color: style.hover,
                    radius: style.row_radius,
                }),
            });
            top += row.height.max(1.0) + style.gap.max(0.0);
        }
    } else {
        for (index, item) in input.items.iter().enumerate() {
            let normal = row_elements(&style, item, row_width, style.text, style.muted, measure);
            let is_selected = selected.contains(&index);
            let selected_elements = if is_selected && !state.multiple {
                row_elements(
                    &style,
                    item,
                    row_width,
                    style.selection_text,
                    style.selection_text,
                    measure,
                )
            } else {
                Vec::new()
            };
            let hovered_elements =
                row_elements(&style, item, row_width, style.text, style.muted, measure);
            let checkbox_progress = if state.multiple {
                super::check_progress(&format!("{}#{index}/checkbox", input.name), is_selected)
            } else {
                0.0
            };
            rows.push(ListBoxRow {
                index,
                top: index as f32 * stride,
                height: style.row_height,
                width: row_width,
                key: None,
                elements: normal,
                selected_elements,
                hovered_elements,
                selected: is_selected,
                checkbox_progress,
                hits: Vec::new(),
                background: None,
                selected_background: if state.multiple {
                    None
                } else {
                    Some(RowBackground {
                        color: style.selection,
                        radius: style.row_radius,
                    })
                },
                hovered_background: Some(RowBackground {
                    color: style.hover,
                    radius: style.row_radius,
                }),
            });
        }
    }

    let mut list = ListBox {
        x: rect.x,
        y: rect.y,
        width: rect.width,
        height: rect.height,
        radius: style.radius,
        fill: Some(style.background),
        edge_color: style.border,
        edge_width: style.border_width,
        content_gap: style.content_gap,
        gap: style.gap,
        auto_item_gap_averaging: style.auto_item_gap_averaging,
        align: ListBoxAlign::Left,
        rows,
        row_count,
        scroll_offset,
        content_width: content_width + checkbox_slot,
        h_scroll_offset: state.h_scroll.get(),
        content_height,
        allow_select: true,
        selected_index: if state.multiple {
            -1
        } else {
            selected.first().map_or(-1, |index| *index as i32)
        },
        auto_center_selected: false,
        hovered_index: None,
        checkbox,
        region_name: input.name.to_owned(),
    };

    // 夹紧后回写句柄，让应用与窗口壳看到同一个受限偏移。
    list.scroll_offset = list.clamp_scroll();
    list.h_scroll_offset = list.clamp_h_scroll();
    state.scroll.set(list.scroll_offset);
    state.h_scroll.set(list.h_scroll_offset);

    // `pointer` 已经是相对列表盒左上角的坐标，直接和 0..尺寸 比。
    if let Some((x, y)) = pointer
        && x >= 0.0
        && x <= rect.width
        && y >= 0.0
        && y <= rect.height
        && let Some(index) = list.row_at(y)
    {
        list.hovered_index = Some(index as i32);
    }

    for row in &list.rows {
        let action = input.prebuilt.map_or_else(
            || {
                input
                    .items
                    .get(row.index)
                    .and_then(|item| item.action.as_deref())
            },
            |rows| rows.get(row.index).and_then(|row| row.action.as_deref()),
        );
        let Some(action) = action else {
            continue;
        };
        let Some(view_top) = list.row_view_top(row) else {
            continue;
        };
        let top = view_top.max(0.0);
        let bottom = (view_top + row.height).min(viewport);
        if bottom <= top {
            continue;
        }
        let region_top = rect.y + edge + gap + top;
        let region_height = bottom - top;
        super::push_region(
            regions,
            action,
            HitShape::Rect(HitRect::new(
                rect.x + edge + gap,
                region_top,
                available,
                region_height,
            )),
            drawn,
            clip,
        );
    }

    elements.push(Element::ListBox(list));
}

#[allow(clippy::too_many_arguments)]
fn row_elements<F>(
    style: &ListBoxStyle,
    item: &ListItem,
    width: f32,
    text: Color,
    muted: Color,
    measure: &mut F,
) -> Vec<Element>
where
    F: FnMut(&str, FontSlot, f32) -> (f32, f32),
{
    let mut elements = Vec::new();
    let (_, title_height) = measure(&item.title, style.font, style.size);
    elements.push(Element::Text {
        x: style.padding_x,
        y: ((style.row_height - title_height) / 2.0).max(0.0),
        text: item.title.clone(),
        size: style.size,
        slot: style.font,
        family: None,
        ligatures: true,
        color: text,
        italic: false,
    });
    if let Some(detail) = &item.detail {
        let (detail_width, detail_height) = measure(detail, style.font, style.muted_size);
        elements.push(Element::Text {
            x: (width - style.padding_x - detail_width).max(style.padding_x),
            y: ((style.row_height - detail_height) / 2.0).max(0.0),
            text: detail.clone(),
            size: style.muted_size,
            slot: style.font,
            family: None,
            ligatures: true,
            color: muted,
            italic: false,
        });
    }
    elements
}

impl View {
    /// 加一个单列列表盒（子页面容器）；行点击走 `ListItem::action` 的 `RegionClicked`。
    ///
    /// `state` 每帧传 `clone()`：选中的行由应用更新，滚动偏移是共享句柄，
    /// 拖动滚动条 / 滚轮由窗口壳直接写，应用不用自己接鼠标。
    /// 指针位置（[`View::pointer`]）用来算行悬停。
    pub fn list_box(
        &mut self,
        name: impl Into<String>,
        items: &[ListItem],
        mut style: ListBoxStyle,
        state: ListBoxState,
    ) -> cloud_ui_core::NodeId {
        style.height = style.height_for_rows(items.len());
        let mut node = cloud_ui_core::Node::new(cloud_ui_core::NodeKind::ListBox);
        node.width = cloud_ui_core::SizeSpec::Auto;
        node.height = cloud_ui_core::SizeSpec::Fixed(style.height);
        self.push(
            node,
            super::Widget::ListBox {
                name: name.into(),
                items: items.to_vec(),
                style,
                state,
                prebuilt: None,
            },
        )
    }

    /// 与 [`View::list_box`] 相同，但行内容已经由行模板预排版好。
    pub(crate) fn list_box_rows(
        &mut self,
        name: impl Into<String>,
        mut style: ListBoxStyle,
        state: ListBoxState,
        rows: Vec<PrebuiltRow>,
    ) -> cloud_ui_core::NodeId {
        style.height = style.height_for_row_heights(rows.iter().map(|row| row.height));
        let mut node = cloud_ui_core::Node::new(cloud_ui_core::NodeKind::ListBox);
        node.width = cloud_ui_core::SizeSpec::Auto;
        node.height = cloud_ui_core::SizeSpec::Fixed(style.height);
        self.push(
            node,
            super::Widget::ListBox {
                name: name.into(),
                items: Vec::new(),
                style,
                state,
                prebuilt: Some(rows),
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::ListBoxStyle;

    #[test]
    fn max_visible_items_decides_the_box_height() {
        let style = ListBoxStyle {
            height: 200.0,
            max_visible_items: 3,
            row_height: 30.0,
            gap: 2.0,
            content_gap: 4.0,
            border_width: 1.0,
            ..ListBoxStyle::default()
        };
        // 没有行时只剩边框 / 内衬；项目少时按行缩短；超过上限固定三行。
        assert_eq!(style.height_for_rows(0), 10.0);
        assert_eq!(style.height_for_rows(2), 2.0 * 32.0 + 10.0);
        assert_eq!(style.height_for_rows(9), 3.0 * 32.0 + 10.0);
        // 行模板的高度不固定，按前几行实际高度累加。
        assert_eq!(
            style.height_for_row_heights([20.0, 40.0, 60.0, 80.0].into_iter()),
            20.0 + 2.0 + 40.0 + 2.0 + 60.0 + 10.0
        );
        // 0 = 沿用固定高度。
        let fixed = ListBoxStyle {
            max_visible_items: 0,
            ..style
        };
        assert_eq!(fixed.height_for_rows(9), 200.0);
    }
}
