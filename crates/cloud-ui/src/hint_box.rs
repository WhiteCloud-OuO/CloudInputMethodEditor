//! `hint_box`：17 物理像素的圆形提示图标 + 悬停时淡入的提示辅助窗口。
//!
//! 图标由圆环、`i` 的点和竖线组成；点 / 竖线固定 1.3 / 1 物理像素。
//! 指针进入圆形命中区域后创建辅助窗口（只有一块 `text_block`），220ms 淡入；
//! 离开后从当前不透明度淡出，结束时销毁窗口。位置优先放在图标下方，空间不够
//! 翻到上方，并夹进图标所在显示器的工作区；窗口移动时每帧重新贴到图标旁边。

use std::time::{Duration, Instant};

use cloud_ui_core::Edges;
use cloud_ui_render::{Color, Document, Element, FontSlot, HitShape, PathCommand};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::WindowsAndMessaging::{
    SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
};

use crate::app::{Application, Context, WindowId, WindowOptions};
use crate::monitor;
use crate::view::{
    SelfDrawingPanelContext, SelfDrawingPanelStyle, StackStyle, TextBlockStyle, Theme, View,
};

/// 图标设计尺寸（物理像素）。
pub const ICON_PIXELS: f32 = 17.0;

/// 淡入 / 淡出时长。
const FADE_DURATION: Duration = Duration::from_millis(220);

/// 辅助窗口与图标之间的间隙（物理像素）。
const POPUP_GAP: i32 = 6;

/// 辅助窗口内容的最小 / 最大宽度（点）与内边距。
const POPUP_MIN_WIDTH: f32 = 120.0;
const POPUP_MAX_WIDTH: f32 = 360.0;
const POPUP_PADDING: f32 = 10.0;
const POPUP_RADIUS: f32 = 8.0;
const POPUP_TEXT_SIZE: f32 = 13.0;
const POPUP_LINE_SPACING: f32 = 2.0;

/// 圆形边框宽度（物理像素）。
const BORDER_WIDTH_PX: f32 = 1.0;

/// `i` 的竖线粗细（物理像素）。
const STEM_WIDTH_PX: f32 = 1.0;

/// `i` 的点的直径（物理像素）。
const DOT_DIAMETER_PX: f32 = 1.3;

/// 在自绘面板里画 `hint` 图标；`name` 同时用作圆形命中区域名。
pub fn draw_icon(panel: &mut SelfDrawingPanelContext<'_>, name: &str, shape_color: Color) {
    let width = panel.width();
    let height = panel.height();
    let diameter = width.min(height);
    if diameter <= 0.0 {
        return;
    }
    let cx = width * 0.5;
    let cy = height * 0.5;
    let outer_radius = diameter * 0.5;
    let px = 1.0 / panel.scale().max(0.01);
    let border_width = BORDER_WIDTH_PX * px;
    let inner_radius = (outer_radius - border_width).max(0.0);

    panel.push(Element::Path {
        commands: ring(cx, cy, outer_radius, inner_radius),
        color: shape_color,
    });

    let stem_x = snap_center(cx, px);
    let dot_y = snap_center(cy - diameter * 0.19, px);
    let dot_radius = DOT_DIAMETER_PX * 0.5 * px;
    // 1.3px 的圆覆盖不满整像素，叠两遍让观感与 1px 竖线一致。
    panel.circle(stem_x, dot_y, dot_radius, shape_color);
    panel.circle(stem_x, dot_y, dot_radius, shape_color);

    let stem_top = snap_edge(cy - diameter * 0.03, px);
    let stem_bottom = snap_edge(cy + diameter * 0.28, px);
    panel.line(
        (stem_x, stem_top),
        (stem_x, stem_bottom),
        STEM_WIDTH_PX * px,
        shape_color,
    );

    panel.region_shape(
        name.to_owned(),
        HitShape::Circle {
            cx,
            cy,
            radius: outer_radius,
        },
    );
}

/// 注册给 `AppLayout` 的自绘构建器。
pub fn build_icon(view: &mut View, name: &str, shape_color: Color) -> cloud_ui_core::NodeId {
    let name = name.to_owned();
    let id = view.self_drawing_panel(
        name.clone(),
        SelfDrawingPanelStyle::default(),
        move |panel| {
            draw_icon(panel, &name, shape_color);
        },
    );
    let size = ICON_PIXELS / view.scale().max(0.01);
    view.set_width(id, size);
    view.set_height(id, size);
    id
}

/// 提示文本的字体：名称、字号、字型。
#[derive(Debug, Clone, PartialEq)]
pub struct HintFont {
    /// 字体名称；`None` 用槽位默认字族。
    pub name: Option<String>,
    /// 字号（点）。
    pub size: f32,
    /// 字型。
    pub style: HintFontStyle,
}

impl Default for HintFont {
    fn default() -> Self {
        Self {
            name: None,
            size: POPUP_TEXT_SIZE,
            style: HintFontStyle::Normal,
        }
    }
}

impl HintFont {
    fn weight(&self) -> u16 {
        match self.style {
            HintFontStyle::Bold | HintFontStyle::BoldItalic => 700,
            HintFontStyle::Normal | HintFontStyle::Italic => 400,
        }
    }

    fn italic(&self) -> bool {
        matches!(
            self.style,
            HintFontStyle::Italic | HintFontStyle::BoldItalic
        )
    }
}

/// 字型：常规 / 粗体 / 斜体 / 粗斜体。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HintFontStyle {
    #[default]
    Normal,
    Bold,
    Italic,
    BoldItalic,
}

impl HintFontStyle {
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "normal" | "regular" => Some(Self::Normal),
            "bold" => Some(Self::Bold),
            "italic" => Some(Self::Italic),
            "bold_italic" | "bold italic" | "bold-italic" | "bolditalic" => Some(Self::BoldItalic),
            _ => None,
        }
    }
}

/// 一个 `hint_box` 的跨帧状态：辅助窗口与淡入淡出。
pub struct HintBox {
    name: String,
    text: String,
    text_color: Option<Color>,
    text_font: Option<HintFont>,
    tooltip: Option<Tooltip>,
}

impl HintBox {
    pub fn new(name: String, text: String) -> Self {
        Self {
            name,
            text,
            text_color: None,
            text_font: None,
            tooltip: None,
        }
    }

    pub fn set_text(&mut self, text: String) {
        self.text = text;
    }

    /// 提示文本的颜色 / 字体；`None` 分别用主题正文色和槽位默认字体。
    pub fn set_text_style(&mut self, color: Option<Color>, font: Option<HintFont>) {
        self.text_color = color;
        self.text_font = font;
    }

    /// 每帧推进：`hovered` 来自指针与圆形命中区域；`theme` 用于辅助窗口配色。
    pub fn update(&mut self, ctx: &Context, hovered: bool, theme: Theme) {
        if hovered {
            if self.tooltip.is_none() {
                self.open(ctx, theme);
            } else if self
                .tooltip
                .as_ref()
                .is_some_and(|tooltip| tooltip.target() <= 0.0)
            {
                self.start_fade(1.0);
            }
        } else if self
            .tooltip
            .as_ref()
            .is_some_and(|tooltip| tooltip.target() > 0.0)
        {
            self.start_fade(0.0);
        }
        self.advance();
        self.reposition(ctx);
    }

    /// 是否正在淡入 / 淡出。
    pub fn animating(&self) -> bool {
        self.tooltip
            .as_ref()
            .is_some_and(|tooltip| tooltip.fade.is_some())
    }

    /// 立刻关闭辅助窗口（切页、销毁时用）。
    pub fn close(&mut self) {
        if let Some(tooltip) = self.tooltip.take() {
            tooltip.window.close();
        }
    }

    /// 指针（客户区点）是否落在图标圆形命中区域里。
    pub fn hovered_at(&self, ctx: &Context, pointer: (f32, f32)) -> bool {
        pointer_in_region(ctx, &self.name, pointer)
    }

    fn open(&mut self, ctx: &Context, theme: Theme) {
        let text_color = self.text_color.unwrap_or(theme.text);
        let font = self.text_font.clone();
        if let Some(name) = font.as_ref().and_then(|font| font.name.as_ref()) {
            let _ = ctx.load_font_family(name);
        }
        let (width, height) = popup_size(ctx, &self.text, font.as_ref());
        let Some(window) = ctx.open_window(
            popup_options(width, height),
            HintPopup::new(self.text.clone(), theme, text_color, font),
        ) else {
            return;
        };
        let position = popup_position(ctx, window, &self.name, (width, height));
        if let Some((x, y)) = position {
            set_window_position(window, x, y);
        }
        window.set_opacity(0.0);
        self.tooltip = Some(Tooltip {
            window,
            opacity: 0.0,
            fade: Some(Fade {
                started: Instant::now(),
                from: 0.0,
                to: 1.0,
            }),
            position,
            size: (width, height),
        });
    }

    fn start_fade(&mut self, to: f32) {
        if let Some(tooltip) = &mut self.tooltip {
            tooltip.fade = Some(Fade {
                started: Instant::now(),
                from: tooltip.opacity,
                to,
            });
        }
    }

    fn advance(&mut self) {
        let mut close = false;
        if let Some(tooltip) = &mut self.tooltip
            && let Some(fade) = tooltip.fade
        {
            let elapsed = fade.started.elapsed().as_secs_f32();
            let t = (elapsed / FADE_DURATION.as_secs_f32()).min(1.0);
            let opacity = fade.from + (fade.to - fade.from) * t;
            tooltip.opacity = opacity;
            tooltip.window.set_opacity(opacity);
            if t >= 1.0 {
                tooltip.fade = None;
                close = fade.to <= 0.0;
            }
        }
        if close && let Some(tooltip) = self.tooltip.take() {
            tooltip.window.close();
        }
    }

    fn reposition(&mut self, ctx: &Context) {
        let Some(tooltip) = &mut self.tooltip else {
            return;
        };
        let Some(position) = popup_position(ctx, tooltip.window, &self.name, tooltip.size) else {
            return;
        };
        if tooltip.position == Some(position) {
            return;
        }
        set_window_position(tooltip.window, position.0, position.1);
        tooltip.position = Some(position);
    }
}

#[derive(Debug, Clone, Copy)]
struct Fade {
    started: Instant,
    from: f32,
    to: f32,
}

struct Tooltip {
    window: WindowId,
    opacity: f32,
    fade: Option<Fade>,
    position: Option<(i32, i32)>,
    /// 内容尺寸（点）；位置夹取时换算成物理像素。
    size: (f32, f32),
}

impl Tooltip {
    fn target(&self) -> f32 {
        self.fade.map_or(self.opacity, |fade| fade.to)
    }
}

/// 把辅助窗口摆到图标下方；空间不够时翻到上方，最后夹进显示器工作区。
/// 坐标都是屏幕物理像素；返回值是窗口左上角（已扣掉阴影留白）。
fn popup_position(
    ctx: &Context,
    window: WindowId,
    name: &str,
    size: (f32, f32),
) -> Option<(i32, i32)> {
    let (left, top, width, height) = ctx.region_screen_rect(name)?;
    let scale = ctx.dpi() as f32 / 96.0;
    let popup_width = (size.0 * scale).round() as i32;
    let popup_height = (size.1 * scale).round() as i32;
    let work = monitor::work_area_near_rect(RECT {
        left,
        top,
        right: left + width,
        bottom: top + height,
    });
    let (x, y) = clamp_popup(
        (left, top, width, height),
        (popup_width, popup_height),
        POPUP_GAP,
        (work.left, work.top, work.right, work.bottom),
    );
    let margin = window.shadow_margin().unwrap_or(0);
    Some((x - margin, y - margin))
}

/// 计算辅助窗口内容左上角：优先放图标下方，放不下翻到上方，再夹进工作区。
fn clamp_popup(
    icon: (i32, i32, i32, i32),
    popup: (i32, i32),
    gap: i32,
    work: (i32, i32, i32, i32),
) -> (i32, i32) {
    let (left, top, _width, height) = icon;
    let (popup_width, popup_height) = popup;
    let (work_left, work_top, work_right, work_bottom) = work;
    let max_x = (work_right - popup_width).max(work_left);
    let max_y = (work_bottom - popup_height).max(work_top);
    let x = left.clamp(work_left, max_x);
    let below = top + height + gap;
    let mut y = below;
    if below + popup_height > work_bottom {
        let above = top - gap - popup_height;
        y = if above >= work_top { above } else { max_y };
    }
    (x, y.clamp(work_top, max_y))
}

/// 指针（客户区点）是否落在 `name` 区域的圆形范围里。
fn pointer_in_region(ctx: &Context, name: &str, (x, y): (f32, f32)) -> bool {
    let Some((left, top, width, height)) = ctx.region_screen_rect(name) else {
        return false;
    };
    let scale = ctx.dpi() as f32 / 96.0;
    let margin = ctx.shadow_margin();
    let mut origin = POINT {
        x: margin,
        y: margin,
    };
    unsafe {
        let _ = ClientToScreen(ctx.hwnd(), &mut origin);
    }
    let screen_x = origin.x + (x * scale).round() as i32;
    let screen_y = origin.y + (y * scale).round() as i32;
    let radius = width.min(height) as f32 * 0.5;
    let cx = left as f32 + width as f32 * 0.5;
    let cy = top as f32 + height as f32 * 0.5;
    let dx = screen_x as f32 - cx;
    let dy = screen_y as f32 - cy;
    dx * dx + dy * dy <= radius * radius
}

fn set_window_position(window: WindowId, x: i32, y: i32) {
    let hwnd = HWND(window.raw() as *mut core::ffi::c_void);
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            None,
            x,
            y,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

/// 按提示文本与字体估算辅助窗口尺寸（点）：宽度取最长行，高度按换行后的行数算。
fn popup_size(ctx: &Context, text: &str, font: Option<&HintFont>) -> (f32, f32) {
    let size = font.map_or(POPUP_TEXT_SIZE, |font| font.size.max(1.0));
    let family = font.and_then(|font| font.name.as_deref());
    let measure = |value: &str| {
        ctx.measure_text_family(value, FontSlot::Candidate, size, family, true)
            .0
    };
    let (_, line_height) = ctx.measure_text_family("国", FontSlot::Candidate, size, family, true);
    let max_content = POPUP_MAX_WIDTH - POPUP_PADDING * 2.0;
    let mut lines = 0usize;
    let mut widest = 0.0_f32;
    for paragraph in text.split('\n') {
        let mut line = String::new();
        let mut line_width = 0.0_f32;
        for token in wrap_tokens(paragraph) {
            let token_width = measure(&token);
            if !line.is_empty() && line_width + token_width > max_content {
                widest = widest.max(line_width);
                lines += 1;
                line.clear();
                line_width = 0.0;
            }
            if token_width > max_content && line.is_empty() {
                // 超长单词按字符拆开。
                for ch in token.chars() {
                    let mut buffer = [0u8; 4];
                    let char_width = measure(ch.encode_utf8(&mut buffer));
                    if !line.is_empty() && line_width + char_width > max_content {
                        widest = widest.max(line_width);
                        lines += 1;
                        line.clear();
                        line_width = 0.0;
                    }
                    line.push(ch);
                    line_width += char_width;
                }
            } else {
                line.push_str(&token);
                line_width += token_width;
            }
        }
        widest = widest.max(line_width);
        lines += 1;
    }
    lines = lines.max(1);
    let width = (widest + POPUP_PADDING * 2.0)
        .ceil()
        .clamp(POPUP_MIN_WIDTH, POPUP_MAX_WIDTH);
    let height = (lines as f32 * line_height
        + lines.saturating_sub(1) as f32 * POPUP_LINE_SPACING
        + POPUP_PADDING * 2.0)
        .ceil();
    (width, height)
}

/// 按 CJK / 空白逐字、拉丁单词整体切分，用于估算换行。
fn wrap_tokens(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut word = String::new();
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() || ch.is_ascii_punctuation() {
            word.push(ch);
        } else {
            if !word.is_empty() {
                tokens.push(std::mem::take(&mut word));
            }
            tokens.push(ch.to_string());
        }
    }
    if !word.is_empty() {
        tokens.push(word);
    }
    tokens
}

fn popup_options(width: f32, height: f32) -> WindowOptions {
    WindowOptions {
        title: "hint".to_owned(),
        size: (width, height),
        minimum_width: Some(width),
        minimum_height: Some(height),
        opacity: 0.0,
        show_close: false,
        show_maximize: false,
        show_minimize: false,
        allow_resize: false,
        top_most: true,
        no_activate: true,
        movable: false,
        shadow: true,
        corner_radius: POPUP_RADIUS,
        ..WindowOptions::default()
    }
}

struct HintPopup {
    text: String,
    theme: Theme,
    text_color: Color,
    font: Option<HintFont>,
}

impl HintPopup {
    fn new(text: String, theme: Theme, text_color: Color, font: Option<HintFont>) -> Self {
        Self {
            text,
            theme,
            text_color,
            font,
        }
    }
}

impl Application for HintPopup {
    fn update(&mut self, _ctx: &mut Context) {}

    fn view(&mut self, ctx: &Context) -> Document {
        let font = self.font.clone().unwrap_or_default();
        if let Some(name) = &font.name {
            let _ = ctx.load_font_family(name);
        }
        let (width, height) = ctx.size();
        let mut view = View::new(width, height);
        view.set_dpi(ctx.dpi());
        view.background_rounded(self.theme.surface, POPUP_RADIUS);
        let content = view.column(
            StackStyle {
                gap: 0.0,
                padding: Edges::all(POPUP_PADDING),
            },
            |ui| {
                let text = ui.text_block(
                    self.text.clone(),
                    TextBlockStyle {
                        size: font.size.max(1.0),
                        slot: FontSlot::Candidate,
                        family: font.name.clone(),
                        weight: font.weight(),
                        italic: font.italic(),
                        color: self.text_color,
                        line_spacing: POPUP_LINE_SPACING,
                        auto_text_wrapping: true,
                        max_lines: 0,
                        ellipsis: false,
                    },
                );
                ui.set_width_percent(text, 1.0);
            },
        );
        view.set_width_percent(content, 1.0);
        view.set_height_percent(content, 1.0);
        view.build_with_shaper(ctx)
    }
}

fn snap_center(value: f32, px: f32) -> f32 {
    (value / px).floor() * px + px * 0.5
}

fn snap_edge(value: f32, px: f32) -> f32 {
    (value / px).round() * px
}

fn ring(cx: f32, cy: f32, outer: f32, inner: f32) -> Vec<PathCommand> {
    let mut commands = Vec::with_capacity(12);
    circle_contour(&mut commands, cx, cy, outer, true);
    if inner > 0.0 {
        circle_contour(&mut commands, cx, cy, inner, false);
    }
    commands
}

fn circle_contour(commands: &mut Vec<PathCommand>, cx: f32, cy: f32, radius: f32, clockwise: bool) {
    if radius <= 0.0 {
        return;
    }
    const KAPPA: f32 = 0.552_284_8;
    let k = radius * KAPPA;
    commands.push(PathCommand::MoveTo(cx + radius, cy));
    if clockwise {
        commands.push(PathCommand::CubicTo(
            cx + radius,
            cy + k,
            cx + k,
            cy + radius,
            cx,
            cy + radius,
        ));
        commands.push(PathCommand::CubicTo(
            cx - k,
            cy + radius,
            cx - radius,
            cy + k,
            cx - radius,
            cy,
        ));
        commands.push(PathCommand::CubicTo(
            cx - radius,
            cy - k,
            cx - k,
            cy - radius,
            cx,
            cy - radius,
        ));
        commands.push(PathCommand::CubicTo(
            cx + k,
            cy - radius,
            cx + radius,
            cy - k,
            cx + radius,
            cy,
        ));
    } else {
        commands.push(PathCommand::CubicTo(
            cx + radius,
            cy - k,
            cx + k,
            cy - radius,
            cx,
            cy - radius,
        ));
        commands.push(PathCommand::CubicTo(
            cx - k,
            cy - radius,
            cx - radius,
            cy - k,
            cx - radius,
            cy,
        ));
        commands.push(PathCommand::CubicTo(
            cx - radius,
            cy + k,
            cx - k,
            cy + radius,
            cx,
            cy + radius,
        ));
        commands.push(PathCommand::CubicTo(
            cx + k,
            cy + radius,
            cx + radius,
            cy + k,
            cx + radius,
            cy,
        ));
    }
    commands.push(PathCommand::Close);
}

#[cfg(test)]
mod tests {
    use super::clamp_popup;

    const WORK: (i32, i32, i32, i32) = (0, 0, 1920, 1080);

    #[test]
    fn popup_stays_below_when_there_is_room() {
        assert_eq!(
            clamp_popup((100, 50, 17, 17), (300, 96), 6, WORK),
            (100, 73)
        );
    }

    #[test]
    fn popup_flips_above_near_the_bottom_edge() {
        assert_eq!(
            clamp_popup((100, 1000, 17, 17), (300, 96), 6, WORK),
            (100, 898)
        );
    }

    #[test]
    fn popup_clamps_to_the_right_edge() {
        assert_eq!(
            clamp_popup((1800, 100, 17, 17), (300, 96), 6, WORK),
            (1620, 123)
        );
    }

    #[test]
    fn popup_stays_inside_when_neither_side_fits() {
        assert_eq!(
            clamp_popup((100, 5, 17, 1000), (300, 96), 6, WORK),
            (100, 984)
        );
    }
}
