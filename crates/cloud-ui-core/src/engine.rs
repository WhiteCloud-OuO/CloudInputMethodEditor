//! measure / arrange 布局引擎。
//!
//! 输入是 [`PageTree`]，输出每个节点的绝对矩形。文字 / 图片的固有尺寸由 [`Measure`] 提供；
//! 核心不依赖具体字体或渲染器。

use crate::geometry::{Point, Rect, Size};
use crate::layout::{Align, Axis, Constraints, Justify};
use crate::page::{Edges, GridTrack, LayoutSpec, Node, NodeId, PageTree, SizeSpec};

/// 测量叶子节点 / 子页面的固有尺寸。
pub trait Measure {
    fn measure(&mut self, node: NodeId, constraints: Constraints) -> Size;
}

/// 没有内容测量时的空实现：`auto` 叶子会得到 0。
#[derive(Debug, Default)]
pub struct NoopMeasure;

impl Measure for NoopMeasure {
    fn measure(&mut self, _node: NodeId, _constraints: Constraints) -> Size {
        Size::ZERO
    }
}

/// 布局结果：每个节点一个矩形，根尺寸单独给出。
#[derive(Debug, Clone)]
pub struct LayoutResult {
    pub rects: Vec<Option<Rect>>,
    pub size: Size,
}

impl LayoutResult {
    pub fn rect(&self, id: NodeId) -> Option<Rect> {
        self.rects.get(id).copied().flatten()
    }
}

/// 对整棵页面树做布局。根节点的 `origin` 是 `(0, 0)`。
pub fn layout(
    tree: &PageTree,
    constraints: Constraints,
    measure: &mut impl Measure,
) -> LayoutResult {
    let mut rects = vec![None; tree.nodes.len()];
    let size = place_node(
        tree,
        tree.root,
        Point::ORIGIN,
        constraints,
        None,
        &mut rects,
        measure,
    );
    LayoutResult { rects, size }
}

/// 计算节点的外框尺寸；不会写入结果。
fn measure_node(
    tree: &PageTree,
    id: NodeId,
    constraints: Constraints,
    measure: &mut impl Measure,
) -> Size {
    let node = &tree.nodes[id];
    if !node.visible {
        return Size::ZERO;
    }
    let width = resolve_axis(node.width, constraints.max_width);
    let height = resolve_axis(node.height, constraints.max_height);
    if let (Some(width), Some(height)) = (width, height) {
        return clamp_size(node, Size::new(width, height));
    }

    let intrinsic = intrinsic_size(tree, id, constraints, measure);
    clamp_size(
        node,
        Size::new(
            width.unwrap_or(intrinsic.width),
            height.unwrap_or(intrinsic.height),
        ),
    )
}

/// 节点在给定约束下的内容固有尺寸。
fn intrinsic_size(
    tree: &PageTree,
    id: NodeId,
    constraints: Constraints,
    measure: &mut impl Measure,
) -> Size {
    let node = &tree.nodes[id];
    let width = resolve_axis(node.width, constraints.max_width);
    let height = resolve_axis(node.height, constraints.max_height);
    if let (Some(width), Some(height)) = (width, height) {
        return clamp_size(node, Size::new(width, height));
    }

    if !node.is_layout_host() || node.children.is_empty() {
        let measured = measure.measure(
            id,
            Constraints {
                min_width: 0.0,
                max_width: width.unwrap_or(constraints.max_width),
                min_height: 0.0,
                max_height: height.unwrap_or(constraints.max_height),
            },
        );
        return clamp_size(
            node,
            Size::new(
                width.unwrap_or(measured.width) + node.padding.horizontal(),
                height.unwrap_or(measured.height) + node.padding.vertical(),
            ),
        );
    }

    let content_width = width
        .map(|width| node.content_width(width))
        .unwrap_or((constraints.max_width - node.padding.horizontal()).max(0.0));
    let content_height = height
        .map(|height| node.content_height(height))
        .unwrap_or((constraints.max_height - node.padding.vertical()).max(0.0));
    let mut temp = vec![None; tree.nodes.len()];
    let used = layout_children(
        tree,
        id,
        Point::ORIGIN,
        Size::new(content_width, content_height),
        &mut temp,
        measure,
    );
    clamp_size(
        node,
        Size::new(
            width.unwrap_or(used.width + node.padding.horizontal()),
            height.unwrap_or(used.height + node.padding.vertical()),
        ),
    )
}

/// 在 `origin` 放置节点并递归布局子节点。
fn place_node(
    tree: &PageTree,
    id: NodeId,
    origin: Point,
    constraints: Constraints,
    forced: Option<Size>,
    rects: &mut [Option<Rect>],
    measure: &mut impl Measure,
) -> Size {
    let node = &tree.nodes[id];
    if !node.visible {
        if let Some(slot) = rects.get_mut(id) {
            *slot = None;
        }
        return Size::ZERO;
    }
    let size = forced
        .map(|size| clamp_size(node, size))
        .unwrap_or_else(|| measure_node(tree, id, constraints, measure));
    if let Some(slot) = rects.get_mut(id) {
        *slot = Some(Rect::new(origin.x, origin.y, size.width, size.height));
    }
    if node.children.is_empty() {
        return size;
    }
    let content = node.content_size(size);
    layout_children(
        tree,
        id,
        Point::new(origin.x + node.padding.left, origin.y + node.padding.top),
        content,
        rects,
        measure,
    );
    size
}

fn layout_children(
    tree: &PageTree,
    id: NodeId,
    origin: Point,
    content: Size,
    rects: &mut [Option<Rect>],
    measure: &mut impl Measure,
) -> Size {
    let node = &tree.nodes[id];
    let flow: Vec<NodeId> = node
        .children
        .iter()
        .copied()
        .filter(|child| {
            tree.nodes[*child].visible && tree.nodes[*child].position == crate::Position::Flow
        })
        .collect();
    let absolutely_positioned: Vec<NodeId> = node
        .children
        .iter()
        .copied()
        .filter(|child| {
            tree.nodes[*child].visible && tree.nodes[*child].position == crate::Position::Absolute
        })
        .collect();

    let used = {
        // 滚动容器只放宽**内容主轴**：纵向滚动容器里的列可以长于视口，
        // 但宽度仍按视口夹紧；绝对定位子节点仍以视口为坐标范围。
        let flow_content = if node.scroll_vertical {
            Size::new(content.width, f32::INFINITY)
        } else {
            content
        };
        match &node.layout {
            LayoutSpec::Linear { gap } => {
                layout_linear(tree, &flow, origin, flow_content, *gap, rects, measure)
            }
            LayoutSpec::Flex {
                direction,
                wrap,
                justify,
                align,
                gap,
            } => layout_flex(
                tree,
                &flow,
                origin,
                flow_content,
                *direction,
                *wrap,
                *justify,
                *align,
                *gap,
                cross_definite(node, *direction),
                rects,
                measure,
            ),
            LayoutSpec::Grid {
                columns,
                rows,
                gap,
                row_gap,
                column_gap,
                min_column_width,
            } => layout_grid(
                tree,
                &flow,
                origin,
                flow_content,
                columns,
                rows,
                *gap,
                *row_gap,
                *column_gap,
                *min_column_width,
                rects,
                measure,
            ),
            LayoutSpec::Responsive {
                gap,
                min_item_width: _,
            } => layout_responsive(tree, &flow, origin, flow_content, *gap, rects, measure),
        }
    };

    for child in absolutely_positioned {
        place_absolute(tree, child, origin, content, rects, measure);
    }
    used
}

fn layout_linear(
    tree: &PageTree,
    children: &[NodeId],
    origin: Point,
    content: Size,
    gap: f32,
    rects: &mut [Option<Rect>],
    measure: &mut impl Measure,
) -> Size {
    let constraints = constraints_for(content);
    let mut x = 0.0;
    let mut height: f32 = 0.0;
    for (index, child) in children.iter().enumerate() {
        if index > 0 {
            x += gap;
        }
        let child_constraints = Constraints {
            min_width: 0.0,
            max_width: content.width.max(0.0),
            min_height: 0.0,
            max_height: content.height.max(0.0),
        };
        let size = measure_node(tree, *child, constraints, measure);
        place_node(
            tree,
            *child,
            Point::new(origin.x + x, origin.y),
            child_constraints,
            Some(size),
            rects,
            measure,
        );
        x += size.width;
        height = height.max(size.height);
    }
    Size::new(x, height)
}

#[allow(clippy::too_many_arguments)]
fn layout_flex(
    tree: &PageTree,
    children: &[NodeId],
    origin: Point,
    content: Size,
    direction: Axis,
    wrap: bool,
    justify: Justify,
    align: Align,
    gap: f32,
    cross_definite: bool,
    rects: &mut [Option<Rect>],
    measure: &mut impl Measure,
) -> Size {
    if children.is_empty() {
        return Size::ZERO;
    }
    let main = match direction {
        Axis::Row => content.width,
        Axis::Column => content.height,
    };
    let constraints = constraints_for(content);

    let items: Vec<(NodeId, Size, Edges)> = children
        .iter()
        .map(|child| {
            let node = &tree.nodes[*child];
            let size = measure_node(tree, *child, constraints, measure);
            (*child, size, node.margin)
        })
        .collect();

    let mut lines: Vec<Vec<usize>> = Vec::new();
    let mut current_line = Vec::new();
    let mut line_main = 0.0;
    for (index, (_, size, margin)) in items.iter().enumerate() {
        let item_main = main_size(*size, direction) + main_margin(*margin, direction);
        let next = if current_line.is_empty() {
            item_main
        } else {
            line_main + gap + item_main
        };
        if wrap && !current_line.is_empty() && next > main {
            lines.push(std::mem::take(&mut current_line));
            line_main = 0.0;
        }
        line_main += if current_line.is_empty() {
            item_main
        } else {
            gap + item_main
        };
        current_line.push(index);
    }
    if !current_line.is_empty() {
        lines.push(current_line);
    }

    let mut cursor_cross = 0.0;
    let mut used_main: f32 = 0.0;
    let mut used_cross: f32 = 0.0;
    for (line_index, line) in lines.iter().enumerate() {
        if line_index > 0 {
            cursor_cross += gap;
        }
        // 可增长控件如果量出来就占满整行（例如自动宽度的文本编辑框，`measure` 直接返回
        // 可用宽度），先按 0 参与剩余空间分配；否则它会把整行吃光、自己被挤出容器。
        let base_main = |index: usize| -> f32 {
            let (child, size, _) = items[index];
            let measured = main_size(size, direction);
            if tree.nodes[child].grow > 0.0 && main.is_finite() && measured >= main {
                0.0
            } else {
                measured
            }
        };
        let line_main_size: f32 = line
            .iter()
            .map(|index| {
                let (_, _, margin) = items[*index];
                base_main(*index) + main_margin(margin, direction)
            })
            .sum::<f32>()
            + gap * line.len().saturating_sub(1) as f32;
        let line_cross_size = line
            .iter()
            .map(|index| {
                let (_, size, margin) = items[*index];
                cross_size(size, direction) + cross_margin(margin, direction)
            })
            .fold(0.0, f32::max);
        // 不换行时整条 flex 线占满容器的交叉轴：子项的 `Align::Center` / `End` / `Stretch`
        // 要相对容器对齐，而不是相对「最宽的那个兄弟」。只有容器交叉轴**确定**时才这样做；
        // Auto 的行高 / 列宽仍由内容撑开，否则 Row 里的 flex_spacer 会把整行拉到父容器高度。
        let container_cross = cross_size(content, direction);
        let line_cross_size = if wrap || !cross_definite || !container_cross.is_finite() {
            line_cross_size
        } else {
            line_cross_size.max(container_cross)
        };
        let free = if main.is_finite() {
            (main - line_main_size).max(0.0)
        } else {
            0.0
        };
        let grow_total: f32 = line
            .iter()
            .map(|index| tree.nodes[items[*index].0].grow.max(0.0))
            .sum();
        let mut targets = Vec::with_capacity(line.len());
        for index in line {
            let (child, size, margin) = items[*index];
            // 与上面 `base_main` 一致：占满整行的可增长控件从 0 开始加 `grow` 分到的空间。
            let mut target = if tree.nodes[child].grow > 0.0
                && main.is_finite()
                && main_size(size, direction) >= main
            {
                match direction {
                    Axis::Row => Size::new(0.0, size.height),
                    Axis::Column => Size::new(size.width, 0.0),
                }
            } else {
                size
            };
            if free > 0.0 && grow_total > 0.0 {
                let extra = free * tree.nodes[child].grow.max(0.0) / grow_total;
                target = match direction {
                    Axis::Row => Size::new(target.width + extra, target.height),
                    Axis::Column => Size::new(target.width, target.height + extra),
                };
            }
            let child_align = tree.nodes[child].align_self.unwrap_or(align);
            if let Align::Stretch = child_align {
                target = match direction {
                    Axis::Row => {
                        Size::new(target.width, (line_cross_size - margin.vertical()).max(0.0))
                    }
                    Axis::Column => Size::new(
                        (line_cross_size - margin.horizontal()).max(0.0),
                        target.height,
                    ),
                };
            }
            targets.push(target);
        }
        // 标了 `truncate` 的文字比剩余宽度还长时按剩余宽度重新量一次，用省略号截断，
        // 而不是顶出容器盖到下一列。固定尺寸的控件不受影响（它们的测量不认约束）。
        if direction == Axis::Row {
            let mut used = 0.0;
            for (position, index) in line.iter().enumerate() {
                let (child, _, margin) = items[*index];
                let remaining = (main - used - margin.horizontal()).max(0.0);
                if tree.nodes[child].truncate && targets[position].width > remaining {
                    let clamped = measure_node(
                        tree,
                        child,
                        Constraints {
                            max_width: remaining,
                            ..constraints
                        },
                        measure,
                    );
                    targets[position].width = clamped.width.min(remaining).max(0.0);
                }
                used += main_size(targets[position], direction) + main_margin(margin, direction);
                if position + 1 < line.len() {
                    used += gap;
                }
            }
        }
        let target_main = targets
            .iter()
            .zip(line.iter())
            .map(|(target, index)| {
                let (_, _, margin) = items[*index];
                main_size(*target, direction) + main_margin(margin, direction)
            })
            .sum::<f32>()
            + gap * line.len().saturating_sub(1) as f32;
        let justify_free = if !main.is_finite() {
            // 滚动容器里的列高是无限：这时没有「剩余空间」可分配，居中 / 靠后都按 0 起点。
            0.0
        } else if grow_total > 0.0 && free > 0.0 {
            0.0
        } else {
            (main - target_main).max(0.0)
        };
        let (start, between) = justify_offset(justify, justify_free, line.len());
        let mut cursor_main = start;
        for (position, index) in line.iter().enumerate() {
            if position > 0 {
                cursor_main += between;
            }
            let (child, size, margin) = items[*index];
            let target = targets[position];
            let child_align = tree.nodes[child].align_self.unwrap_or(align);
            let cross_offset = match child_align {
                Align::Start => 0.0,
                Align::Center => (line_cross_size - cross_size(size, direction)).max(0.0) / 2.0,
                Align::End => (line_cross_size - cross_size(size, direction)).max(0.0),
                Align::Stretch => 0.0,
            };
            let origin = match direction {
                Axis::Row => Point::new(
                    origin.x + cursor_main + margin.left,
                    origin.y + cursor_cross + cross_offset + margin.top,
                ),
                Axis::Column => Point::new(
                    origin.x + cursor_cross + cross_offset + margin.left,
                    origin.y + cursor_main + margin.top,
                ),
            };
            place_node(
                tree,
                child,
                origin,
                constraints_for(content),
                Some(target),
                rects,
                measure,
            );
            cursor_main += main_size(target, direction) + main_margin(margin, direction) + gap;
            // 自动高度 / 宽度只算内容本身，不含 justify 的起始偏移；否则居中 / 靠后会把容器越量越大。
            used_main = used_main.max(target_main);
        }
        cursor_cross += line_cross_size;
        used_cross = cursor_cross;
    }
    if direction == Axis::Row {
        Size::new(used_main.min(main).max(0.0), used_cross)
    } else {
        Size::new(used_cross, used_main.min(main).max(0.0))
    }
}

#[allow(clippy::too_many_arguments)]
fn layout_grid(
    tree: &PageTree,
    children: &[NodeId],
    origin: Point,
    content: Size,
    columns: &[GridTrack],
    rows: &[GridTrack],
    gap: f32,
    row_gap: Option<f32>,
    column_gap: Option<f32>,
    min_column_width: Option<f32>,
    rects: &mut [Option<Rect>],
    measure: &mut impl Measure,
) -> Size {
    if children.is_empty() {
        return Size::ZERO;
    }
    let constraints = constraints_for(content);
    let column_gap = column_gap.unwrap_or(gap).max(0.0);
    let row_gap = row_gap.unwrap_or(gap).max(0.0);
    // 自动列：按容器宽度算能放下几列等宽格子（至少 1 列、至多每格一个）。
    let auto_columns: Option<Vec<GridTrack>> =
        min_column_width.filter(|width| *width > 0.0).map(|width| {
            let count = if content.width.is_finite() {
                let count = ((content.width + column_gap) / (width + column_gap)).floor();
                (count as usize).clamp(1, children.len())
            } else {
                1
            };
            vec![GridTrack::Fraction(1.0); count]
        });
    let columns: &[GridTrack] = auto_columns.as_deref().unwrap_or(columns);
    let base_columns = columns.len().max(1);

    let measured: Vec<(NodeId, Size)> = children
        .iter()
        .map(|child| (*child, measure_node(tree, *child, constraints, measure)))
        .collect();

    // 显式列决定自动流每行放几个；没有显式列时按 1 列。
    let mut flow_columns = base_columns;
    for (child, _) in &measured {
        let node = &tree.nodes[*child];
        if let Some(column) = node.grid_column {
            flow_columns = flow_columns.max(column + node.column_span.max(1));
        }
    }

    let mut occupied: Vec<Vec<bool>> = Vec::new();
    let mut placements: Vec<(NodeId, Size, usize, usize, usize, usize)> = Vec::new();
    let mut cursor = (0usize, 0usize);
    for (child, size) in measured {
        let node = &tree.nodes[child];
        let column_span = node.column_span.max(1).min(flow_columns);
        let row_span = node.row_span.max(1);
        let (column, row) = match (node.grid_column, node.grid_row) {
            (Some(column), Some(row)) => (column, row),
            (Some(column), None) => (
                column,
                first_free_row(&occupied, column, column_span, row_span),
            ),
            (None, Some(row)) => (
                first_free_column(&occupied, row, column_span, row_span, flow_columns),
                row,
            ),
            (None, None) => {
                let (row, column) =
                    next_free_cell(&occupied, cursor, column_span, row_span, flow_columns);
                (column, row)
            }
        };
        ensure_cells(&mut occupied, row + row_span, flow_columns);
        fill_cells(&mut occupied, row, column, row_span, column_span);
        if node.grid_column.is_none() && node.grid_row.is_none() {
            cursor = (row, column + column_span);
            if cursor.1 >= flow_columns {
                cursor = (row + 1, 0);
            }
        }
        placements.push((child, size, column, row, column_span, row_span));
    }

    let column_count = columns.len().max(
        placements
            .iter()
            .map(|(_, _, column, _, span, _)| column + span)
            .max()
            .unwrap_or(1),
    );
    let row_count = rows.len().max(
        placements
            .iter()
            .map(|(_, _, _, row, _, span)| row + span)
            .max()
            .unwrap_or(1),
    );

    let mut widths = resolve_tracks(
        columns,
        column_count,
        content.width,
        |index| {
            placements
                .iter()
                .filter(|(_, _, column, _, span, _)| *span == 1 && *column == index)
                .map(|(_, size, _, _, _, _)| size.width)
                .fold(0.0, f32::max)
        },
        column_gap,
    );

    // 列宽定下来后，再按单元格宽度重新量一次：自动换行的文本在整张 grid 的宽度下
    // 可能只算一行，放进窄列后换成两行，行高按旧值就会不够、文字压到下一行。
    let column_count_actual = widths.len();
    for (child, size, column, _row, column_span, _row_span) in &mut placements {
        let end = (*column + *column_span).min(column_count_actual);
        let cell_width = widths[*column..end].iter().sum::<f32>()
            + column_gap * column_span.saturating_sub(1) as f32;
        if cell_width.is_finite() && cell_width > 0.0 {
            let cell_constraints = Constraints {
                min_width: 0.0,
                max_width: cell_width,
                min_height: 0.0,
                max_height: content.height.max(0.0),
            };
            *size = measure_node(tree, *child, cell_constraints, measure);
        }
    }

    let mut heights = resolve_tracks(
        rows,
        row_count,
        content.height,
        |index| {
            placements
                .iter()
                .filter(|(_, _, _, row, _, span)| *span == 1 && *row == index)
                .map(|(_, size, _, _, _, _)| size.height)
                .fold(0.0, f32::max)
        },
        row_gap,
    );

    // 跨行 / 跨列内容放不下时，把差额平摊到它覆盖的轨道上。
    for (_, size, column, row, column_span, row_span) in &placements {
        if *column_span > 1 {
            grow_span(&mut widths, *column, *column_span, size.width, column_gap);
        }
        if *row_span > 1 {
            grow_span(&mut heights, *row, *row_span, size.height, row_gap);
        }
    }

    let column_offsets = track_offsets(&widths, column_gap);
    let row_offsets = track_offsets(&heights, row_gap);
    for (child, _, column, row, column_span, row_span) in placements {
        let column = column.min(widths.len().saturating_sub(1));
        let row = row.min(heights.len().saturating_sub(1));
        let end_column = (column + column_span).min(widths.len());
        let end_row = (row + row_span).min(heights.len());
        let width = widths[column..end_column].iter().sum::<f32>()
            + column_gap * end_column.saturating_sub(column).saturating_sub(1) as f32;
        let height = heights[row..end_row].iter().sum::<f32>()
            + row_gap * end_row.saturating_sub(row).saturating_sub(1) as f32;
        // `align_self: stretch` 的格子（表格单元格）撑满整格，内容才能在行高里居中。
        let forced = (tree.nodes[child].align_self == Some(Align::Stretch))
            .then_some(Size::new(width, height));
        place_node(
            tree,
            child,
            Point::new(
                origin.x + column_offsets[column],
                origin.y + row_offsets[row],
            ),
            constraints_for(Size::new(width, height)),
            forced,
            rects,
            measure,
        );
    }

    let used_width =
        widths.iter().sum::<f32>() + column_gap * widths.len().saturating_sub(1) as f32;
    let used_height =
        heights.iter().sum::<f32>() + row_gap * heights.len().saturating_sub(1) as f32;
    Size::new(used_width, used_height)
}

fn cell_free(
    occupied: &[Vec<bool>],
    row: usize,
    column: usize,
    row_span: usize,
    column_span: usize,
) -> bool {
    for line in occupied.iter().skip(row).take(row_span) {
        for cell in line.iter().skip(column).take(column_span) {
            if *cell {
                return false;
            }
        }
    }
    true
}

fn ensure_cells(occupied: &mut Vec<Vec<bool>>, rows: usize, columns: usize) {
    if occupied.len() < rows {
        occupied.resize(rows, vec![false; columns]);
    }
    for line in occupied.iter_mut() {
        if line.len() < columns {
            line.resize(columns, false);
        }
    }
}

fn fill_cells(
    occupied: &mut [Vec<bool>],
    row: usize,
    column: usize,
    row_span: usize,
    column_span: usize,
) {
    for line in occupied.iter_mut().skip(row).take(row_span) {
        for cell in line.iter_mut().skip(column).take(column_span) {
            *cell = true;
        }
    }
}

fn first_free_row(
    occupied: &[Vec<bool>],
    column: usize,
    column_span: usize,
    row_span: usize,
) -> usize {
    let mut row = 0;
    while !cell_free(occupied, row, column, row_span, column_span) {
        row += 1;
    }
    row
}

fn first_free_column(
    occupied: &[Vec<bool>],
    row: usize,
    column_span: usize,
    row_span: usize,
    columns: usize,
) -> usize {
    let span = column_span.max(1).min(columns.max(1));
    let last = columns.saturating_sub(span);
    for column in 0..=last {
        if cell_free(occupied, row, column, row_span, span) {
            return column;
        }
    }
    0
}

fn next_free_cell(
    occupied: &[Vec<bool>],
    start: (usize, usize),
    column_span: usize,
    row_span: usize,
    columns: usize,
) -> (usize, usize) {
    let columns = columns.max(1);
    let span = column_span.max(1).min(columns);
    let mut row = start.0;
    let mut column = start.1.min(columns.saturating_sub(span));
    loop {
        if column + span > columns {
            row += 1;
            column = 0;
            continue;
        }
        if cell_free(occupied, row, column, row_span, span) {
            return (row, column);
        }
        column += 1;
    }
}

fn grow_span(tracks: &mut [f32], start: usize, span: usize, required: f32, gap: f32) {
    let end = (start + span).min(tracks.len());
    if end <= start {
        return;
    }
    let available = tracks[start..end].iter().sum::<f32>() + gap * (end - start - 1) as f32;
    let deficit = required - available;
    if deficit <= 0.0 {
        return;
    }
    let share = deficit / (end - start) as f32;
    for track in &mut tracks[start..end] {
        *track += share;
    }
}

fn track_offsets(tracks: &[f32], gap: f32) -> Vec<f32> {
    let mut offsets = Vec::with_capacity(tracks.len());
    let mut cursor = 0.0_f32;
    for (index, size) in tracks.iter().enumerate() {
        if index > 0 {
            cursor += gap;
        }
        offsets.push(cursor);
        cursor += size;
    }
    offsets
}

fn layout_responsive(
    tree: &PageTree,
    children: &[NodeId],
    origin: Point,
    content: Size,
    gap: f32,
    rects: &mut [Option<Rect>],
    measure: &mut impl Measure,
) -> Size {
    let constraints = constraints_for(content);
    let items: Vec<(NodeId, Size)> = children
        .iter()
        .map(|child| (*child, measure_node(tree, *child, constraints, measure)))
        .collect();
    let mut lines: Vec<Vec<usize>> = Vec::new();
    let mut line = Vec::new();
    let mut line_width = 0.0;
    for (index, (_, size)) in items.iter().enumerate() {
        let next = if line.is_empty() {
            size.width
        } else {
            line_width + gap + size.width
        };
        if !line.is_empty() && content.width.is_finite() && next > content.width {
            lines.push(std::mem::take(&mut line));
            line_width = 0.0;
        }
        line_width += if line.is_empty() {
            size.width
        } else {
            gap + size.width
        };
        line.push(index);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    let mut y = 0.0;
    let mut used_width: f32 = 0.0;
    for (line_index, line) in lines.iter().enumerate() {
        if line_index > 0 {
            y += gap;
        }
        let height = line
            .iter()
            .map(|index| items[*index].1.height)
            .fold(0.0, f32::max);
        let mut x = 0.0;
        for index in line {
            let (child, size) = items[*index];
            place_node(
                tree,
                child,
                Point::new(origin.x + x, origin.y + y),
                constraints,
                Some(size),
                rects,
                measure,
            );
            x += size.width + gap;
        }
        used_width = used_width.max((x - gap).max(0.0));
        y += height;
    }
    Size::new(used_width, y)
}

fn place_absolute(
    tree: &PageTree,
    id: NodeId,
    content_origin: Point,
    content: Size,
    rects: &mut [Option<Rect>],
    measure: &mut impl Measure,
) {
    let node = &tree.nodes[id];
    let constraints = constraints_for(content);
    let measured = measure_node(tree, id, constraints, measure);
    let width = resolve_axis(node.width, content.width)
        .or_else(|| match (node.insets.left, node.insets.right) {
            (Some(left), Some(right)) => Some((content.width - left - right).max(0.0)),
            _ => None,
        })
        .unwrap_or(measured.width);
    let height = resolve_axis(node.height, content.height)
        .or_else(|| match (node.insets.top, node.insets.bottom) {
            (Some(top), Some(bottom)) => Some((content.height - top - bottom).max(0.0)),
            _ => None,
        })
        .unwrap_or(measured.height);
    let x = node
        .insets
        .left
        .or_else(|| node.insets.right.map(|right| content.width - right - width))
        .unwrap_or(0.0);
    let y = node
        .insets
        .top
        .or_else(|| {
            node.insets
                .bottom
                .map(|bottom| content.height - bottom - height)
        })
        .unwrap_or(0.0);
    place_node(
        tree,
        id,
        Point::new(content_origin.x + x, content_origin.y + y),
        constraints_for(Size::new(width, height)),
        Some(Size::new(width, height)),
        rects,
        measure,
    );
}

fn resolve_tracks(
    tracks: &[GridTrack],
    count: usize,
    available: f32,
    auto_size: impl Fn(usize) -> f32,
    gap: f32,
) -> Vec<f32> {
    let mut sizes = vec![0.0; count.max(tracks.len())];
    let mut fixed = 0.0;
    let mut fractions = 0.0;
    for (index, size) in sizes.iter_mut().enumerate() {
        let track = tracks.get(index).copied().unwrap_or(GridTrack::Auto);
        let value = match track {
            GridTrack::Fixed(value) => value,
            GridTrack::Percent(percent) if available.is_finite() => available * percent,
            GridTrack::Auto | GridTrack::Percent(_) => auto_size(index),
            GridTrack::Fraction(fraction) => {
                fractions += fraction.max(0.0);
                0.0
            }
        };
        *size = value;
        fixed += value;
    }
    let gaps = gap * sizes.len().saturating_sub(1) as f32;
    if fractions > 0.0 && available.is_finite() {
        let remaining = (available - fixed - gaps).max(0.0);
        for (index, size) in sizes.iter_mut().enumerate() {
            if let Some(GridTrack::Fraction(fraction)) = tracks.get(index) {
                *size = remaining * fraction.max(0.0) / fractions;
            }
        }
    }
    sizes
}

fn resolve_axis(spec: SizeSpec, available: f32) -> Option<f32> {
    match spec {
        SizeSpec::Fixed(value) => Some(value),
        SizeSpec::Percent(percent) if available.is_finite() => Some(available * percent),
        SizeSpec::Auto | SizeSpec::Percent(_) => None,
    }
}

fn clamp_size(node: &Node, size: Size) -> Size {
    Size::new(
        size.width.clamp(node.min_width, node.max_width),
        size.height.clamp(node.min_height, node.max_height),
    )
}

fn constraints_for(size: Size) -> Constraints {
    Constraints {
        min_width: 0.0,
        max_width: size.width.max(0.0),
        min_height: 0.0,
        max_height: size.height.max(0.0),
    }
}

fn main_size(size: Size, direction: Axis) -> f32 {
    match direction {
        Axis::Row => size.width,
        Axis::Column => size.height,
    }
}

fn cross_size(size: Size, direction: Axis) -> f32 {
    match direction {
        Axis::Row => size.height,
        Axis::Column => size.width,
    }
}

/// 容器的交叉轴尺寸是否由样式确定（Fixed / Percent）；Auto 仍由内容撑开。
fn cross_definite(node: &Node, direction: Axis) -> bool {
    match direction {
        Axis::Row => !matches!(node.height, SizeSpec::Auto),
        Axis::Column => !matches!(node.width, SizeSpec::Auto),
    }
}

fn main_margin(margin: Edges, direction: Axis) -> f32 {
    match direction {
        Axis::Row => margin.horizontal(),
        Axis::Column => margin.vertical(),
    }
}

fn cross_margin(margin: Edges, direction: Axis) -> f32 {
    match direction {
        Axis::Row => margin.vertical(),
        Axis::Column => margin.horizontal(),
    }
}

fn justify_offset(justify: Justify, free: f32, count: usize) -> (f32, f32) {
    match justify {
        Justify::Start => (0.0, 0.0),
        Justify::Center => (free / 2.0, 0.0),
        Justify::End => (free, 0.0),
        Justify::SpaceBetween if count > 1 => (0.0, free / (count - 1) as f32),
        Justify::SpaceAround if count > 0 => (free / count as f32 / 2.0, free / count as f32),
        Justify::SpaceEvenly if count > 0 => (free / (count + 1) as f32, free / (count + 1) as f32),
        Justify::SpaceBetween | Justify::SpaceAround | Justify::SpaceEvenly => (0.0, 0.0),
    }
}

#[cfg(test)]
mod tests {
    use super::{LayoutResult, Measure, NoopMeasure, layout};
    use crate::geometry::{Rect, Size};
    use crate::layout::{Align, Axis, Constraints, Justify, Position};
    use crate::page::{GridTrack, LayoutSpec, Node, NodeKind, PageTree, SizeSpec};

    struct FixedMeasure;
    impl Measure for FixedMeasure {
        fn measure(&mut self, _node: usize, constraints: Constraints) -> Size {
            Size::new(constraints.max_width.min(10.0), 20.0)
        }
    }

    struct FillMeasure;
    impl Measure for FillMeasure {
        fn measure(&mut self, _node: usize, constraints: Constraints) -> Size {
            Size::new(constraints.max_width, 20.0)
        }
    }

    /// 窄列里的内容会换行：宽度小于 100 时高度变 60。
    struct WrapMeasure;
    impl Measure for WrapMeasure {
        fn measure(&mut self, _node: usize, constraints: Constraints) -> Size {
            let height = if constraints.max_width < 100.0 {
                60.0
            } else {
                20.0
            };
            Size::new(constraints.max_width, height)
        }
    }

    fn fixed(width: f32, height: f32) -> Node {
        let mut node = Node::new(NodeKind::Control);
        node.width = SizeSpec::Fixed(width);
        node.height = SizeSpec::Fixed(height);
        node
    }

    fn rect(result: &LayoutResult, id: usize) -> Rect {
        result.rect(id).expect("node should have a rect")
    }

    /// 居中 / 靠后只影响子项在容器里的位置，不能让 Auto 高度的容器把自己量得比内容更高
    /// （滚动容器里因此会把整页撑大、滚一下就跑到空白处）。
    #[test]
    fn centered_column_auto_height_ignores_justify_offset() {
        let mut tree = PageTree::new(Node::new(NodeKind::Page));
        tree.nodes[0].width = SizeSpec::Fixed(100.0);
        tree.nodes[0].height = SizeSpec::Fixed(200.0);
        let mut column = Node::new(NodeKind::Container);
        column.layout = LayoutSpec::Flex {
            direction: Axis::Column,
            wrap: false,
            justify: Justify::Center,
            align: Align::Start,
            gap: 0.0,
        };
        let column = tree.push(column);
        let first = tree.push(fixed(10.0, 20.0));
        let second = tree.push(fixed(10.0, 20.0));
        tree.nodes[column].children = vec![first, second];
        tree.nodes[0].children = vec![column];
        let result = layout(
            &tree,
            Constraints::tight(Size::new(100.0, 200.0)),
            &mut NoopMeasure,
        );
        assert_eq!(
            rect(&result, column).height,
            40.0,
            "Auto 高度应为内容高度，不含 justify 偏移"
        );
        assert_eq!(rect(&result, first).y, 0.0);
        assert_eq!(rect(&result, second).y, 20.0);
    }

    #[test]
    fn linear_lays_children_out_in_a_row_with_gap() {
        let mut tree = PageTree::new(Node::new(NodeKind::Page));
        tree.nodes[0].layout = LayoutSpec::Linear { gap: 4.0 };
        tree.nodes[0].width = SizeSpec::Fixed(100.0);
        tree.nodes[0].height = SizeSpec::Fixed(40.0);
        let first = tree.push(fixed(20.0, 10.0));
        let second = tree.push(fixed(30.0, 12.0));
        tree.nodes[0].children = vec![first, second];
        let result = layout(
            &tree,
            Constraints::tight(Size::new(100.0, 40.0)),
            &mut NoopMeasure,
        );
        assert_eq!(rect(&result, first), Rect::new(0.0, 0.0, 20.0, 10.0));
        assert_eq!(rect(&result, second), Rect::new(24.0, 0.0, 30.0, 12.0));
    }

    #[test]
    fn padded_container_gives_children_the_inset_width() {
        let mut tree = PageTree::new(Node::new(NodeKind::Page));
        tree.nodes[0].width = SizeSpec::Fixed(100.0);
        tree.nodes[0].height = SizeSpec::Fixed(60.0);
        tree.nodes[0].layout = LayoutSpec::Flex {
            direction: Axis::Column,
            wrap: false,
            justify: Justify::Start,
            align: Align::Start,
            gap: 0.0,
        };
        let mut column = Node::new(NodeKind::Stem);
        column.padding = crate::page::Edges::all(20.0);
        column.layout = LayoutSpec::Flex {
            direction: Axis::Column,
            wrap: false,
            justify: Justify::Start,
            align: Align::Start,
            gap: 0.0,
        };
        let column = tree.push(column);
        let inner = tree.push(Node::new(NodeKind::Control));
        tree.nodes[column].children = vec![inner];
        tree.nodes[0].children = vec![column];
        let result = layout(
            &tree,
            Constraints::tight(Size::new(100.0, 60.0)),
            &mut FillMeasure,
        );
        // 内边距 20 两侧：子节点最多 60 宽，自己 60 + 40 = 100，不会溢出页面。
        assert_eq!(rect(&result, column), Rect::new(0.0, 0.0, 100.0, 60.0));
        assert_eq!(rect(&result, inner), Rect::new(20.0, 20.0, 60.0, 20.0));
    }

    #[test]
    fn flex_justify_center_and_cross_center() {
        let mut tree = PageTree::new(Node::new(NodeKind::Page));
        tree.nodes[0].layout = LayoutSpec::Flex {
            direction: Axis::Row,
            wrap: false,
            justify: Justify::Center,
            align: Align::Center,
            gap: 10.0,
        };
        tree.nodes[0].width = SizeSpec::Fixed(100.0);
        tree.nodes[0].height = SizeSpec::Fixed(50.0);
        let first = tree.push(fixed(20.0, 10.0));
        let second = tree.push(fixed(20.0, 20.0));
        tree.nodes[0].children = vec![first, second];
        let result = layout(
            &tree,
            Constraints::tight(Size::new(100.0, 50.0)),
            &mut NoopMeasure,
        );
        // 两项 + 10 gap = 50，剩余 50，从 25 开始；交叉轴按容器高度 50 居中。
        assert_eq!(rect(&result, first), Rect::new(25.0, 20.0, 20.0, 10.0));
        assert_eq!(rect(&result, second), Rect::new(55.0, 15.0, 20.0, 20.0));
    }

    #[test]
    fn a_row_with_auto_height_keeps_its_intrinsic_cross_size() {
        let mut tree = PageTree::new(Node::new(NodeKind::Page));
        tree.nodes[0].layout = LayoutSpec::Flex {
            direction: Axis::Column,
            wrap: false,
            justify: Justify::Start,
            align: Align::Start,
            gap: 0.0,
        };
        tree.nodes[0].width = SizeSpec::Fixed(100.0);
        tree.nodes[0].height = SizeSpec::Fixed(100.0);
        let row = tree.push(Node::new(NodeKind::Stem));
        tree.nodes[row].layout = LayoutSpec::Flex {
            direction: Axis::Row,
            wrap: false,
            justify: Justify::Start,
            align: Align::Center,
            gap: 0.0,
        };
        let first = tree.push(fixed(20.0, 10.0));
        let spacer = tree.push(fixed(0.0, 0.0));
        tree.nodes[spacer].grow = 1.0;
        let second = tree.push(fixed(20.0, 10.0));
        tree.nodes[row].children = vec![first, spacer, second];
        let after = tree.push(fixed(100.0, 10.0));
        tree.nodes[0].children = vec![row, after];

        let result = layout(
            &tree,
            Constraints::tight(Size::new(100.0, 100.0)),
            &mut NoopMeasure,
        );
        assert_eq!(rect(&result, row), Rect::new(0.0, 0.0, 100.0, 10.0));
        assert_eq!(rect(&result, after), Rect::new(0.0, 10.0, 100.0, 10.0));
    }

    #[test]
    fn flex_grow_uses_the_remaining_main_axis() {
        let mut tree = PageTree::new(Node::new(NodeKind::Page));
        tree.nodes[0].layout = LayoutSpec::Flex {
            direction: Axis::Row,
            wrap: false,
            justify: Justify::Start,
            align: Align::Start,
            gap: 0.0,
        };
        tree.nodes[0].width = SizeSpec::Fixed(100.0);
        tree.nodes[0].height = SizeSpec::Fixed(20.0);
        let first = tree.push(fixed(20.0, 10.0));
        tree.nodes[first].grow = 1.0;
        let second = tree.push(fixed(20.0, 10.0));
        tree.nodes[0].children = vec![first, second];
        let result = layout(
            &tree,
            Constraints::tight(Size::new(100.0, 20.0)),
            &mut NoopMeasure,
        );
        assert_eq!(rect(&result, first), Rect::new(0.0, 0.0, 80.0, 10.0));
        assert_eq!(rect(&result, second), Rect::new(80.0, 0.0, 20.0, 10.0));
    }

    #[test]
    fn auto_columns_split_the_row_evenly() {
        let mut tree = PageTree::new(Node::new(NodeKind::Page));
        tree.nodes[0].layout = LayoutSpec::Grid {
            columns: Vec::new(),
            rows: Vec::new(),
            gap: 10.0,
            row_gap: None,
            column_gap: None,
            min_column_width: Some(100.0),
        };
        tree.nodes[0].width = SizeSpec::Fixed(340.0);
        tree.nodes[0].height = SizeSpec::Fixed(200.0);
        let items: Vec<_> = (0..4).map(|_| tree.push(fixed(10.0, 10.0))).collect();
        tree.nodes[0].children = items.clone();
        let result = layout(
            &tree,
            Constraints::tight(Size::new(340.0, 200.0)),
            &mut NoopMeasure,
        );
        // (340 + 10) / (100 + 10) = 3.18 → 3 列，列宽 (340 - 2 × 10) / 3。
        let column = (340.0 - 20.0) / 3.0;
        let first = rect(&result, items[0]);
        assert!((first.width - 10.0).abs() < 0.01, "子项仍按自己的宽度摆放");
        for (index, item) in items.iter().take(3).enumerate() {
            let placed = rect(&result, *item);
            let expected = index as f32 * (column + 10.0);
            assert!(
                (placed.x - expected).abs() < 0.01,
                "第 {index} 列左边缘应在 {expected}，实际 {}",
                placed.x
            );
        }
        let fourth = rect(&result, items[3]);
        assert!(fourth.y > first.y, "第 4 项换到第二行");
        assert!((fourth.x - first.x).abs() < 0.01);
    }

    #[test]
    fn grow_child_fills_the_remainder_instead_of_overflowing() {
        struct FillMeasure {
            fill: usize,
        }
        impl Measure for FillMeasure {
            fn measure(&mut self, node: usize, constraints: Constraints) -> Size {
                // 文本编辑框这类“填满”控件：量出来的宽度就是可用宽度。
                if node == self.fill {
                    Size::new(constraints.max_width, 20.0)
                } else {
                    Size::new(10.0, 10.0)
                }
            }
        }

        let mut tree = PageTree::new(Node::new(NodeKind::Page));
        tree.nodes[0].layout = LayoutSpec::Flex {
            direction: Axis::Row,
            wrap: false,
            justify: Justify::Start,
            align: Align::Start,
            gap: 8.0,
        };
        tree.nodes[0].width = SizeSpec::Fixed(600.0);
        tree.nodes[0].height = SizeSpec::Fixed(40.0);
        let label = tree.push(fixed(190.0, 20.0));
        let fill = tree.push(Node::new(NodeKind::Control));
        tree.nodes[fill].height = SizeSpec::Fixed(20.0);
        tree.nodes[fill].grow = 1.0;
        tree.nodes[0].children = vec![label, fill];
        let result = layout(
            &tree,
            Constraints::tight(Size::new(600.0, 40.0)),
            &mut FillMeasure { fill },
        );
        let placed = rect(&result, fill);
        assert!((placed.x - 198.0).abs() < 0.01, "标签 190 + 间距 8");
        assert!(
            (placed.width - 402.0).abs() < 0.01,
            "可增长控件占满剩余 402，实际 {}",
            placed.width
        );
        assert!(placed.x + placed.width <= 600.01, "不能顶出容器");
    }

    #[test]
    fn grid_places_children_in_tracks() {
        let mut tree = PageTree::new(Node::new(NodeKind::Page));
        tree.nodes[0].layout = LayoutSpec::Grid {
            columns: vec![GridTrack::Fixed(30.0), GridTrack::Fixed(40.0)],
            rows: vec![GridTrack::Auto],
            gap: 5.0,
            row_gap: None,
            column_gap: None,
            min_column_width: None,
        };
        tree.nodes[0].width = SizeSpec::Fixed(100.0);
        tree.nodes[0].height = SizeSpec::Fixed(50.0);
        let first = tree.push(fixed(10.0, 10.0));
        let second = tree.push(fixed(20.0, 20.0));
        tree.nodes[0].children = vec![first, second];
        let result = layout(
            &tree,
            Constraints::tight(Size::new(100.0, 50.0)),
            &mut NoopMeasure,
        );
        assert_eq!(rect(&result, first), Rect::new(0.0, 0.0, 10.0, 10.0));
        assert_eq!(rect(&result, second), Rect::new(35.0, 0.0, 20.0, 20.0));
    }

    #[test]
    fn grid_remeasures_cells_at_their_column_width() {
        let mut tree = PageTree::new(Node::new(NodeKind::Page));
        tree.nodes[0].layout = LayoutSpec::Grid {
            columns: vec![GridTrack::Fixed(120.0), GridTrack::Fixed(80.0)],
            rows: Vec::new(),
            gap: 0.0,
            row_gap: None,
            column_gap: None,
            min_column_width: None,
        };
        tree.nodes[0].width = SizeSpec::Fixed(200.0);
        tree.nodes[0].height = SizeSpec::Fixed(200.0);
        let wide = tree.push(Node::new(NodeKind::Control));
        let narrow = tree.push(Node::new(NodeKind::Control));
        let next_row = tree.push(Node::new(NodeKind::Control));
        tree.nodes[wide].grid_column = Some(0);
        tree.nodes[wide].grid_row = Some(0);
        tree.nodes[narrow].grid_column = Some(1);
        tree.nodes[narrow].grid_row = Some(0);
        tree.nodes[next_row].grid_column = Some(0);
        tree.nodes[next_row].grid_row = Some(1);
        tree.nodes[0].children = vec![wide, narrow, next_row];
        let result = layout(
            &tree,
            Constraints::tight(Size::new(200.0, 200.0)),
            &mut WrapMeasure,
        );
        assert_eq!(
            rect(&result, next_row).y,
            60.0,
            "窄列换成两行后，下一行要跟着下移"
        );
    }

    #[test]
    fn grid_span_grows_the_covered_tracks() {
        let mut tree = PageTree::new(Node::new(NodeKind::Page));
        tree.nodes[0].layout = LayoutSpec::Grid {
            columns: vec![GridTrack::Fixed(20.0), GridTrack::Fixed(30.0)],
            rows: vec![GridTrack::Auto],
            gap: 0.0,
            row_gap: None,
            column_gap: Some(5.0),
            min_column_width: None,
        };
        tree.nodes[0].width = SizeSpec::Fixed(100.0);
        tree.nodes[0].height = SizeSpec::Fixed(50.0);
        let wide = tree.push(fixed(100.0, 10.0));
        tree.nodes[wide].column_span = 2;
        let next = tree.push(fixed(20.0, 10.0));
        tree.nodes[0].children = vec![wide, next];
        let result = layout(
            &tree,
            Constraints::tight(Size::new(100.0, 50.0)),
            &mut NoopMeasure,
        );
        // 20 + 30 + 5 = 55 < 100，差额平摊到两列；跨列项拿到整行 100。
        assert_eq!(rect(&result, wide), Rect::new(0.0, 0.0, 100.0, 10.0));
        assert_eq!(rect(&result, next), Rect::new(0.0, 10.0, 20.0, 10.0));
    }

    #[test]
    fn grid_auto_flow_skips_occupied_cells() {
        let mut tree = PageTree::new(Node::new(NodeKind::Page));
        tree.nodes[0].layout = LayoutSpec::Grid {
            columns: vec![GridTrack::Fixed(20.0), GridTrack::Fixed(20.0)],
            rows: vec![GridTrack::Auto, GridTrack::Auto],
            gap: 0.0,
            row_gap: None,
            column_gap: None,
            min_column_width: None,
        };
        tree.nodes[0].width = SizeSpec::Fixed(50.0);
        tree.nodes[0].height = SizeSpec::Fixed(50.0);
        let explicit = tree.push(fixed(20.0, 10.0));
        tree.nodes[explicit].grid_column = Some(1);
        tree.nodes[explicit].grid_row = Some(0);
        let auto_first = tree.push(fixed(20.0, 10.0));
        let auto_second = tree.push(fixed(20.0, 10.0));
        let auto_third = tree.push(fixed(20.0, 10.0));
        tree.nodes[0].children = vec![explicit, auto_first, auto_second, auto_third];
        let result = layout(
            &tree,
            Constraints::tight(Size::new(50.0, 50.0)),
            &mut NoopMeasure,
        );
        assert_eq!(rect(&result, explicit), Rect::new(20.0, 0.0, 20.0, 10.0));
        assert_eq!(rect(&result, auto_first), Rect::new(0.0, 0.0, 20.0, 10.0));
        assert_eq!(rect(&result, auto_second), Rect::new(0.0, 10.0, 20.0, 10.0));
        assert_eq!(rect(&result, auto_third), Rect::new(20.0, 10.0, 20.0, 10.0));
    }

    #[test]
    fn grid_row_span_grows_the_covered_rows() {
        let mut tree = PageTree::new(Node::new(NodeKind::Page));
        tree.nodes[0].layout = LayoutSpec::Grid {
            columns: vec![GridTrack::Fixed(20.0)],
            rows: vec![GridTrack::Auto, GridTrack::Auto],
            gap: 0.0,
            row_gap: Some(2.0),
            column_gap: None,
            min_column_width: None,
        };
        tree.nodes[0].width = SizeSpec::Fixed(20.0);
        tree.nodes[0].height = SizeSpec::Fixed(60.0);
        let tall = tree.push(fixed(20.0, 30.0));
        tree.nodes[tall].row_span = 2;
        let next = tree.push(fixed(20.0, 10.0));
        tree.nodes[0].children = vec![tall, next];
        let result = layout(
            &tree,
            Constraints::tight(Size::new(20.0, 60.0)),
            &mut NoopMeasure,
        );
        // 两行各 14 + 行距 2 = 30；下一项落到第三行。
        assert_eq!(rect(&result, tall), Rect::new(0.0, 0.0, 20.0, 30.0));
        assert_eq!(rect(&result, next), Rect::new(0.0, 32.0, 20.0, 10.0));
    }

    #[test]
    fn responsive_wraps_to_the_next_line() {
        let mut tree = PageTree::new(Node::new(NodeKind::Page));
        tree.nodes[0].layout = LayoutSpec::Responsive {
            gap: 5.0,
            min_item_width: None,
        };
        tree.nodes[0].width = SizeSpec::Fixed(50.0);
        tree.nodes[0].height = SizeSpec::Fixed(80.0);
        let first = tree.push(fixed(30.0, 10.0));
        let second = tree.push(fixed(30.0, 10.0));
        tree.nodes[0].children = vec![first, second];
        let result = layout(
            &tree,
            Constraints::tight(Size::new(50.0, 80.0)),
            &mut NoopMeasure,
        );
        assert_eq!(rect(&result, first), Rect::new(0.0, 0.0, 30.0, 10.0));
        assert_eq!(rect(&result, second), Rect::new(0.0, 15.0, 30.0, 10.0));
    }

    #[test]
    fn absolute_node_is_outside_the_flow() {
        let mut tree = PageTree::new(Node::new(NodeKind::Page));
        tree.nodes[0].layout = LayoutSpec::Linear { gap: 0.0 };
        tree.nodes[0].width = SizeSpec::Fixed(100.0);
        tree.nodes[0].height = SizeSpec::Fixed(50.0);
        let flow = tree.push(fixed(10.0, 10.0));
        let mut absolute = fixed(20.0, 20.0);
        absolute.position = Position::Absolute;
        absolute.insets.right = Some(5.0);
        absolute.insets.top = Some(6.0);
        let absolute = tree.push(absolute);
        tree.nodes[0].children = vec![flow, absolute];
        let result = layout(
            &tree,
            Constraints::tight(Size::new(100.0, 50.0)),
            &mut NoopMeasure,
        );
        assert_eq!(rect(&result, flow), Rect::new(0.0, 0.0, 10.0, 10.0));
        assert_eq!(rect(&result, absolute), Rect::new(75.0, 6.0, 20.0, 20.0));
    }

    #[test]
    fn auto_size_uses_the_measure_callback() {
        let mut tree = PageTree::new(Node::new(NodeKind::Page));
        tree.nodes[0].layout = LayoutSpec::Linear { gap: 0.0 };
        let child = tree.push(Node::new(NodeKind::Control));
        tree.nodes[0].children = vec![child];
        let result = layout(&tree, Constraints::loose(), &mut FixedMeasure);
        assert_eq!(result.size, Size::new(10.0, 20.0));
        assert_eq!(rect(&result, child), Rect::new(0.0, 0.0, 10.0, 20.0));
    }
}
