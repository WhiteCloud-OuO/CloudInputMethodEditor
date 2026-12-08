//! scrollable_page（可滚动页面）控件容器：固定视口 + 裁剪 + 垂直滚动条。
//!
//! 容器分两类：**控件容器**（如 `panel`、本控件）与**子页面容器**；`scrollable_page`
//! 属于控件容器，里面放任意子控件。`View` 把它们摆进一块
//! [`cloud_ui_render::SelfDrawingPanel`]（`clip = true`），渲染器先画到独立画布再合成，
//! 超出视口的部分自然被裁掉。行列表请用 `list_box`，那里有整行 / 均匀间隙规则。
//! 滚动偏移是共享句柄（[`ScrollablePageState`]），拖动滚动条 / 滚轮由窗口壳直接写；
//! 内容高度 / 可滚范围从 [`ScrollablePageMetrics`] 读。

use cloud_ui_core::{Edges, Rect};
use cloud_ui_render::{
    CONTROL_RADIUS, Color, Element, SCROLLBAR_INSET, SCROLLBAR_MIN_THUMB_RATIO,
    SCROLLBAR_THICKNESS, SCROLLBAR_THUMB_COLOR, SCROLLBAR_TRACK_COLOR, ScrollHandle,
    SelfDrawingPanel, scrollbar_max_length,
};

/// 滚轮一格对应最大滚动范围的比例（10%）：按滚动条百分比滚，而不是按可见行 / 控件滚。
pub(super) const WHEEL_STEP_RATIO: f32 = 0.1;

/// 可滚动页面的外观参数（点）。
#[derive(Debug, Clone, Copy)]
pub struct ScrollablePageStyle {
    /// 视口高度。
    pub height: f32,

    /// 客户区与控件边界之间的间隙；缺省与列表盒的 `content_gap` 一致。
    pub client_gap: f32,

    /// 客户区内、内容四周的留白。
    pub padding: Edges,

    /// 子控件之间的空隙（加在列布局上）。
    pub gap: f32,

    /// 底板颜色；`None` = 透明。
    pub background: Option<Color>,

    /// 底板圆角。
    pub radius: f32,

    /// 是否画右侧滚动条。
    pub scrollbar: bool,

    /// 滚动条宽度。
    pub scrollbar_width: f32,

    /// 滚动条轨道颜色。
    pub track: Color,

    /// 滚动条滑块颜色。
    pub thumb: Color,
}

impl Default for ScrollablePageStyle {
    fn default() -> Self {
        Self {
            height: 200.0,
            client_gap: super::list_box::DEFAULT_CONTENT_GAP,
            padding: Edges::default(),
            gap: 8.0,
            background: None,
            radius: CONTROL_RADIUS,
            scrollbar: true,
            scrollbar_width: SCROLLBAR_THICKNESS,
            track: SCROLLBAR_TRACK_COLOR,
            thumb: SCROLLBAR_THUMB_COLOR,
        }
    }
}

impl ScrollablePageStyle {
    /// 固定视口高度的快捷构造。
    pub fn with_height(height: f32) -> Self {
        Self {
            height,
            ..Self::default()
        }
    }

    /// 带内边距的快捷构造。
    pub fn padded(height: f32, padding: f32, gap: f32) -> Self {
        Self {
            height,
            padding: Edges::all(padding),
            gap,
            ..Self::default()
        }
    }
}

/// 可滚动页面的每帧状态。
///
/// 滚动偏移是 [`ScrollHandle`]：建一次、跨帧持有，每帧把 `clone()` 传给
/// [`View::scrollable_page`]。窗口壳拖动滚动条 / 滚轮时直接写句柄。
#[derive(Debug, Clone, Default)]
pub struct ScrollablePageState {
    /// 垂直滚动偏移句柄（点）；由 `build` 夹紧。
    pub offset: ScrollHandle,
}

/// 一次布局后的可滚范围。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ScrollablePageMetrics {
    /// 客户区（视口）在文档里的矩形（点）；应用用它判断滚轮 / 点击落在哪个滚动容器上。
    pub rect: Rect,

    /// 客户区里的内容总高度（点）。
    pub content_height: f32,

    /// 客户区高度（点）。
    pub viewport_height: f32,
}

impl ScrollablePageMetrics {
    /// 最多能滚多远。
    pub fn max_scroll(&self) -> f32 {
        (self.content_height - self.viewport_height).max(0.0)
    }

    /// 把偏移夹在合法范围内。
    pub fn clamp(&self, offset: f32) -> f32 {
        offset.clamp(0.0, self.max_scroll())
    }
}

/// 可滚动页面内容区的内边距：客户区间隙 + 应用 padding；启用滚动条时在右侧预留滚动条宽度。
pub(super) fn content_padding(style: &ScrollablePageStyle) -> Edges {
    let gap = style.client_gap.max(0.0);
    let mut padding = style.padding;
    padding.top += gap;
    padding.right += gap;
    padding.bottom += gap;
    padding.left += gap;
    if style.scrollbar {
        padding.right += style.scrollbar_width.max(1.0) + SCROLLBAR_INSET;
    }
    padding
}

/// 客户区（页面局部坐标）：页面矩形向内缩进 `client_gap`，右侧再让出滚动条宽度。
pub(super) fn client_rect(style: &ScrollablePageStyle, width: f32, height: f32) -> Rect {
    let gap = style.client_gap.max(0.0);
    let right = gap
        + if style.scrollbar {
            style.scrollbar_width.max(1.0) + SCROLLBAR_INSET
        } else {
            0.0
        };
    Rect::new(
        gap,
        gap,
        (width - gap - right).max(0.0),
        (height - gap * 2.0).max(0.0),
    )
}

/// 客户区裁剪面板：只裁子控件，本身不画背景（页面背景由外层面板画）。
pub(super) fn client_panel(rect: Rect) -> SelfDrawingPanel {
    SelfDrawingPanel {
        x: rect.x,
        y: rect.y,
        width: rect.width,
        height: rect.height,
        clip: true,
        opacity: 255,
        draw: Vec::new(),
        children: Vec::new(),
        regions: Vec::new(),
    }
}

/// 建一块空的裁剪面板（背景）；子控件由 `View` 往里填。
pub(super) fn panel(style: &ScrollablePageStyle, rect: Rect) -> SelfDrawingPanel {
    let mut draw = Vec::new();
    if let Some(color) = style.background {
        draw.push(Element::Rect {
            x: 0.0,
            y: 0.0,
            width: rect.width,
            height: rect.height,
            radius: style.radius,
            color,
        });
    }
    SelfDrawingPanel {
        x: rect.x,
        y: rect.y,
        width: rect.width,
        height: rect.height,
        clip: true,
        opacity: 255,
        draw,
        children: Vec::new(),
        regions: Vec::new(),
    }
}

/// 滚动条在面板里的两条矩形（左上角 + 宽高，面板坐标）。
#[derive(Debug, Clone, Copy)]
pub(super) struct ScrollbarRects {
    pub track: (f32, f32, f32, f32),
    pub thumb: (f32, f32, f32, f32),
}

/// 按当前偏移算滚动条的轨道 / 滑块；不需要滚动条时给 `None`。
///
/// 绘制（[`push_scrollbar`]）和窗口壳的命中（`Document.scroll_targets`）共用这一份几何，
/// 保证点中的位置和画出来的位置一致。
pub(super) fn scrollbar_rects(
    style: &ScrollablePageStyle,
    width: f32,
    height: f32,
    metrics: ScrollablePageMetrics,
    offset: f32,
) -> Option<ScrollbarRects> {
    if !style.scrollbar || metrics.max_scroll() <= 0.5 {
        return None;
    }
    let bar_width = style.scrollbar_width.max(1.0);
    let track_x = width - bar_width - SCROLLBAR_INSET;
    let track_y = SCROLLBAR_INSET + style.radius.max(0.0);
    let track_height = scrollbar_max_length(height, style.radius);
    let thumb_height = (track_height * metrics.viewport_height / metrics.content_height.max(1.0))
        .max(bar_width * SCROLLBAR_MIN_THUMB_RATIO)
        .min(track_height);
    let travel = (track_height - thumb_height).max(0.0);
    let ratio = (offset / metrics.max_scroll().max(1.0)).clamp(0.0, 1.0);
    Some(ScrollbarRects {
        track: (track_x, track_y, bar_width, track_height),
        thumb: (track_x, track_y + travel * ratio, bar_width, thumb_height),
    })
}

/// 在内容之后追加滚动条（轨道 + 滑块），保证它盖在子控件上方。
pub(super) fn push_scrollbar(
    panel: &mut SelfDrawingPanel,
    style: &ScrollablePageStyle,
    metrics: ScrollablePageMetrics,
    offset: f32,
) {
    let Some(rects) = scrollbar_rects(style, panel.width, panel.height, metrics, offset) else {
        return;
    };
    let (track_x, track_y, width, track_height) = rects.track;
    let (_, thumb_y, _, thumb_height) = rects.thumb;
    panel.children.push(Element::Rect {
        x: track_x,
        y: track_y,
        width,
        height: track_height,
        radius: width * 0.5,
        color: style.track,
    });
    panel.children.push(Element::Rect {
        x: track_x,
        y: thumb_y,
        width,
        height: thumb_height,
        radius: width * 0.5,
        color: style.thumb,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enabled_scrollbar_reserves_right_padding() {
        let style = ScrollablePageStyle {
            padding: Edges {
                right: 4.0,
                ..Edges::default()
            },
            scrollbar_width: 6.0,
            ..ScrollablePageStyle::default()
        };
        assert_eq!(content_padding(&style).right, 16.0);

        let style = ScrollablePageStyle {
            scrollbar: false,
            ..style
        };
        assert_eq!(content_padding(&style).right, 8.0);
    }

    /// 滑块最短高度 = 滚动条宽度 × 1.5。
    #[test]
    fn scrollbar_thumb_keeps_one_and_a_half_bar_width() {
        let style = ScrollablePageStyle {
            scrollbar_width: 6.0,
            ..ScrollablePageStyle::with_height(100.0)
        };
        let metrics = ScrollablePageMetrics {
            rect: Rect::new(0.0, 0.0, 200.0, 100.0),
            content_height: 100_000.0,
            viewport_height: 100.0,
        };
        let rects = scrollbar_rects(&style, 200.0, 100.0, metrics, 0.0).expect("需要滚动条");
        assert_eq!(rects.thumb.2, 6.0, "滑块宽度 = 滚动条宽度");
        assert_eq!(
            rects.thumb.3,
            6.0 * SCROLLBAR_MIN_THUMB_RATIO,
            "滑块最短高度 = 滚动条宽度 × 1.5"
        );
    }

    #[test]
    fn scrollbar_track_leaves_room_for_rounded_corners() {
        let style = ScrollablePageStyle {
            radius: 8.0,
            ..ScrollablePageStyle::with_height(100.0)
        };
        let metrics = ScrollablePageMetrics {
            rect: Rect::new(0.0, 0.0, 200.0, 100.0),
            content_height: 100_000.0,
            viewport_height: 100.0,
        };
        let rects = scrollbar_rects(&style, 200.0, 100.0, metrics, 0.0).expect("需要滚动条");
        assert_eq!(rects.track.1, 10.0, "顶部 = 内缩 2 + 圆角 8");
        assert_eq!(rects.track.3, 100.0 - 4.0 - 16.0, "高度扣掉圆角 × 2");
    }

    #[test]
    fn client_area_leaves_the_default_gap_and_the_scrollbar() {
        let style = ScrollablePageStyle::with_height(100.0);
        let client = client_rect(&style, 200.0, 100.0);
        assert_eq!(client.x, 4.0);
        assert_eq!(client.y, 4.0);
        assert_eq!(client.width, 200.0 - 4.0 - 4.0 - 6.0 - 2.0);
        assert_eq!(client.height, 100.0 - 8.0);

        let hidden = ScrollablePageStyle {
            scrollbar: false,
            ..style
        };
        assert_eq!(client_rect(&hidden, 200.0, 100.0).width, 192.0);
    }
}
