//! 加载条：静态的非交互进度控件。
//!
//! 由背景胶囊轨道与前景胶囊滑块组成，外观规格参考水平滚动条：厚度 6 点、圆角为厚度一半、
//! 轨道与滑块沿用滚动条的默认颜色。控件不产生任何命中区域，也不进入焦点顺序，状态只由
//! 调用方传入的 `style` / `value` 决定：
//!
//! - `progress`：滑块左端始终贴齐轨道左端，宽度随 `value` 线性增长；
//! - `bounce`：`value < 100` 时固定宽度滑块从左到右、再从右到左循环移动；`value == 100` 时
//!   停成铺满整条轨道的完成状态。

use std::cell::Cell;
use std::time::{Duration, Instant};

use cloud_ui_core::{Node, NodeId, NodeKind, Rect, SizeSpec};
use cloud_ui_render::{
    Element, SCROLLBAR_MIN_THUMB_RATIO, SCROLLBAR_THICKNESS, SCROLLBAR_THUMB_COLOR,
    SCROLLBAR_TRACK_COLOR,
};

use super::View;

/// 加载条缺省宽度（点）；布局里的通用 `width` 可以覆盖。
pub(super) const DEFAULT_WIDTH: f32 = 180.0;

/// 加载条缺省高度（点），与水平滚动条厚度一致。
pub(super) const DEFAULT_HEIGHT: f32 = SCROLLBAR_THICKNESS;

/// `bounce` 滑块单程从左到右（以及随后从右到左）的时长。
pub const BOUNCE_TRAVEL: Duration = Duration::from_millis(1000);

/// `bounce` 固定滑块宽度占轨道宽度的比例；与滚动条滑块缺省长度一致。
const BOUNCE_THUMB_RATIO: f32 = 0.25;

/// 加载条的滑块外观。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LoadingBarStyle {
    /// 滑块左侧与轨道左侧对齐，随 `value` 变宽。
    #[default]
    Progress,

    /// 固定宽度滑块左右往返，直到 `value == 100`。
    Bounce,
}

impl LoadingBarStyle {
    /// JSON / 绑定里的枚举值：`progress` 或 `bounce`。
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim() {
            "progress" => Some(Self::Progress),
            "bounce" => Some(Self::Bounce),
            _ => None,
        }
    }
}

thread_local! {
    /// 本线程第一根往返加载条开始运动的时间；同一线程内的往返加载条共享相位。
    static BOUNCE_STARTED: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// 当前往返位置（0 = 最左，1 = 最右），线性往返，不缓动。
fn bounce_position() -> f32 {
    let now = Instant::now();
    let started = BOUNCE_STARTED.with(|slot| {
        slot.get().unwrap_or_else(|| {
            slot.set(Some(now));
            now
        })
    });
    bounce_phase(now.saturating_duration_since(started))
}

/// 单程时长 `BOUNCE_TRAVEL` 的三角波：0 → 1 → 0 循环。
fn bounce_phase(elapsed: Duration) -> f32 {
    let travel = BOUNCE_TRAVEL.as_secs_f32();
    let phase = (elapsed.as_secs_f32() / travel).rem_euclid(2.0);
    if phase <= 1.0 { phase } else { 2.0 - phase }
}

/// 滑块在控件局部矩形里的 `(x, width)`。
fn thumb_geometry(
    rect: Rect,
    style: LoadingBarStyle,
    value: u8,
    bounce_position: f32,
) -> (f32, f32) {
    let track_width = rect.width.max(0.0);
    let value = value.min(100);
    match style {
        LoadingBarStyle::Progress => (rect.x, track_width * value as f32 / 100.0),
        LoadingBarStyle::Bounce if value >= 100 => (rect.x, track_width),
        LoadingBarStyle::Bounce => {
            let thumb_width = (track_width * BOUNCE_THUMB_RATIO)
                .max(rect.height.max(0.0) * SCROLLBAR_MIN_THUMB_RATIO)
                .min(track_width);
            let travel = (track_width - thumb_width).max(0.0);
            let position = bounce_position.clamp(0.0, 1.0);
            (rect.x + travel * position, thumb_width)
        }
    }
}

impl View {
    /// 一个加载条；静态控件，不产生命中区域，也不进入焦点顺序。
    ///
    /// 缺省尺寸 180 × 6 点，可用 [`View::set_width`] / [`View::set_height`] 或布局字段覆盖；
    /// `value` 大于 100 时按 100 处理。
    pub fn loading_bar(&mut self, style: LoadingBarStyle, value: u8) -> NodeId {
        let mut node = Node::new(NodeKind::Control);
        node.width = SizeSpec::Fixed(DEFAULT_WIDTH);
        node.height = SizeSpec::Fixed(DEFAULT_HEIGHT);
        self.push(
            node,
            super::Widget::LoadingBar {
                style,
                value: value.min(100),
            },
        )
    }
}

/// 绘制轨道与滑块；不登记任何命中区域。
pub(super) fn add(elements: &mut Vec<Element>, rect: Rect, style: LoadingBarStyle, value: u8) {
    let width = rect.width.max(0.0);
    let height = rect.height.max(0.0);
    if width <= 0.0 || height <= 0.0 {
        return;
    }
    let value = value.min(100);
    let radius = height * 0.5;

    elements.push(Element::Rect {
        x: rect.x,
        y: rect.y,
        width,
        height,
        radius,
        color: SCROLLBAR_TRACK_COLOR,
    });

    let (thumb_x, thumb_width) = thumb_geometry(rect, style, value, bounce_position());
    if thumb_width <= 0.0 {
        return;
    }
    elements.push(Element::Rect {
        x: thumb_x,
        y: rect.y,
        width: thumb_width,
        height,
        radius,
        color: SCROLLBAR_THUMB_COLOR,
    });

    if style == LoadingBarStyle::Bounce && value < 100 && width > thumb_width {
        super::FILL_ANIMATING.with(|flag| flag.set(true));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect() -> Rect {
        Rect::new(10.0, 20.0, 200.0, 6.0)
    }

    #[test]
    fn progress_thumb_starts_at_left_and_grows_with_value() {
        let rect = rect();
        let (x0, w0) = thumb_geometry(rect, LoadingBarStyle::Progress, 0, 0.0);
        let (x50, w50) = thumb_geometry(rect, LoadingBarStyle::Progress, 50, 0.0);
        let (x100, w100) = thumb_geometry(rect, LoadingBarStyle::Progress, 100, 0.0);
        let (x_over, w_over) = thumb_geometry(rect, LoadingBarStyle::Progress, 120, 0.0);
        assert_eq!((x0, w0), (10.0, 0.0));
        assert_eq!(x50, 10.0);
        assert!((w50 - 100.0).abs() < 0.001);
        assert_eq!((x100, w100), (10.0, 200.0));
        assert_eq!((x_over, w_over), (10.0, 200.0), "超过 100 自动按 100");
    }

    #[test]
    fn bounce_thumb_keeps_fixed_width_and_ping_pongs() {
        let rect = rect();
        let width = 200.0_f32;
        let thumb = width * BOUNCE_THUMB_RATIO;
        for (position, expected_x) in [(0.0, 10.0), (0.5, 85.0), (1.0, 160.0)] {
            let (x, w) = thumb_geometry(rect, LoadingBarStyle::Bounce, 40, position);
            assert!((w - thumb).abs() < 0.001, "固定宽度：{w}");
            assert!((x - expected_x).abs() < 0.001, "位置 {position}: {x}");
        }
        let (x, w) = thumb_geometry(rect, LoadingBarStyle::Bounce, 100, 0.5);
        assert_eq!((x, w), (10.0, 200.0), "100 时停成满条");
    }

    #[test]
    fn bounce_phase_is_a_triangle_wave_with_one_second_travel() {
        let phase = |ms| bounce_phase(Duration::from_millis(ms));
        assert!((phase(0) - 0.0).abs() < 0.001);
        assert!((phase(500) - 0.5).abs() < 0.001);
        assert!((phase(1000) - 1.0).abs() < 0.001);
        assert!((phase(1500) - 0.5).abs() < 0.001);
        assert!((phase(2000) - 0.0).abs() < 0.001);
        assert!((phase(3000) - 1.0).abs() < 0.001);
    }

    #[test]
    fn short_track_uses_scrollbar_minimum_thumb_length() {
        let rect = Rect::new(0.0, 0.0, 30.0, 6.0);
        let (_, w) = thumb_geometry(rect, LoadingBarStyle::Bounce, 0, 0.0);
        assert!((w - 9.0).abs() < 0.001, "最短 = 厚度 × 1.5：{w}");
    }

    fn measure(text: &str, _slot: cloud_ui_render::FontSlot, size: f32) -> (f32, f32) {
        (text.chars().count() as f32 * size * 0.6, size * 1.25)
    }

    fn bar_rects(document: &cloud_ui_render::Document) -> Vec<(f32, f32, f32, f32, f32)> {
        document
            .elements
            .iter()
            .filter_map(|element| match element {
                Element::Rect {
                    x,
                    y,
                    width,
                    height,
                    radius,
                    ..
                } => Some((*x, *y, *width, *height, *radius)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn view_loading_bar_draws_two_capsules_without_regions() {
        let mut view = View::new(240.0, 60.0);
        view.set_dpi(96);
        view.loading_bar(LoadingBarStyle::Progress, 50);
        let document = view.build(measure);
        assert!(!document.animating, "progress 不需要持续重绘");
        assert!(document.regions.is_empty(), "静态控件不产生命中区域");
        let rects = bar_rects(&document);
        assert_eq!(rects.len(), 2);
        assert_eq!(rects[0], (0.0, 0.0, 180.0, 6.0, 3.0));
        assert_eq!(rects[1], (0.0, 0.0, 90.0, 6.0, 3.0));
        let colors: Vec<_> = document
            .elements
            .iter()
            .filter_map(|element| match element {
                Element::Rect { color, .. } => Some(*color),
                _ => None,
            })
            .collect();
        assert_eq!(colors, [SCROLLBAR_TRACK_COLOR, SCROLLBAR_THUMB_COLOR]);
    }

    #[test]
    fn bounce_animates_until_full() {
        let mut view = View::new(240.0, 60.0);
        view.set_dpi(96);
        view.loading_bar(LoadingBarStyle::Bounce, 0);
        let active = view.build(measure);
        assert!(active.animating, "未满的 bounce 加载条要持续重绘");
        assert!(active.regions.is_empty());
        let rects = bar_rects(&active);
        assert_eq!(rects.len(), 2);
        assert!((rects[1].2 - 45.0).abs() < 0.001, "固定 1/4 轨道宽");
        assert!(rects[1].0 >= 0.0 && rects[1].0 <= 135.0 + 0.001);

        let mut view = View::new(240.0, 60.0);
        view.set_dpi(96);
        view.loading_bar(LoadingBarStyle::Bounce, 100);
        let full = view.build(measure);
        assert!(!full.animating, "100 时停止动画");
        let rects = bar_rects(&full);
        assert_eq!(rects.len(), 2);
        assert_eq!(rects[1], (0.0, 0.0, 180.0, 6.0, 3.0));
    }

    #[test]
    fn progress_zero_draws_only_the_track() {
        let mut view = View::new(240.0, 60.0);
        view.set_dpi(96);
        view.loading_bar(LoadingBarStyle::Progress, 0);
        let document = view.build(measure);
        assert_eq!(bar_rects(&document).len(), 1);
    }
}
