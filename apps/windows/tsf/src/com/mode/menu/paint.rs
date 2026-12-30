//! 托盘菜单的画法：GDI 画圆角白面板、悬停高亮条与菜单文字，像素级补柔和阴影与圆角 alpha。
//!
//! DLL 会被加载进每个应用进程，不链整套渲染库；样式参数与悬浮工具栏的工具弹出菜单同源
//! （Server 经 [`CandidateStyle`] 下发的候选字体 / 字号 / 主题色，圆角 8、内边距 / 行距 8 / 4）。

use windows::Win32::Foundation::{COLORREF, HWND, RECT, SIZE};
use windows::Win32::Graphics::Gdi::{
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, CreateSolidBrush, DEFAULT_CHARSET,
    DeleteObject, FF_DONTCARE, FillRect, GdiFlush, GetDC, GetTextExtentPoint32W, GetTextMetricsW,
    HDC, HFONT, OUT_TT_PRECIS, ReleaseDC, SelectObject, SetBkMode, SetTextColor, TEXTMETRICW,
    TRANSPARENT, TextOutW, VARIABLE_PITCH,
};
use windows::core::{PCWSTR, Result};

use cloudime_platform::protocol::CandidateStyle;

use super::ITEMS;
use crate::com::candidate_window::canvas::{self, Canvas};

/// 系统界面字族（`candidate_family` 为空时的回退）。
const DEFAULT_FACE: &str = "Microsoft YaHei UI";

/// 与 Server 工具弹出菜单 / 竖排候选窗口一致的面板几何（逻辑像素）。
const TEXT_INSET: f32 = 8.0;
const MIN_WIDTH: f32 = 160.0;
const CORNER_RADIUS: f32 = 8.0;

/// 行高比例（与 cloud-ui `FontSpec::with_size` 的 1.25 一致）。
const LINE_HEIGHT_RATIO: f32 = 1.25;

/// 候选面板阴影（与 cloud-ui `Shadow::panel` 一致：模糊 12、下移 6、黑色 alpha 90）。
const SHADOW_BLUR: f32 = 12.0;
const SHADOW_OFFSET_Y: f32 = 6.0;
const SHADOW_MARGIN: f32 = 30.0;
const SHADOW_ALPHA: u32 = 90;

/// 菜单绘制要用的 GDI 字体与物理像素度量。
pub(super) struct MenuResources {
    pub(super) style: CandidateStyle,
    pub(super) scale: f32,
    pub(super) padding: i32,
    pub(super) row_gap: i32,
    pub(super) text_inset: i32,
    pub(super) radius: i32,
    /// 单行文字的行框高与 GDI 实测字高（物理像素）。
    pub(super) text_height: i32,
    pub(super) glyph_height: i32,
    font: HFONT,
}

impl MenuResources {
    /// 按当前 DPI 与 Server 下发的样式建字体。
    pub(super) fn new(style: &CandidateStyle, dpi: u32) -> Self {
        let dpi = dpi.max(96);
        let scale = dpi as f32 / 96.0;
        let font_px = (style.candidate_size * scale).round().max(10.0) as i32;
        let weight = i32::from(style.weight.clamp(100, 900));
        let font = make_font(font_px, weight, &style.candidate_family);
        let padding = (style.padding * scale).round().max(2.0) as i32;
        let row_gap = (style.row_gap * scale).round().max(0.0) as i32;
        let text_inset = (TEXT_INSET * scale).round() as i32;
        let radius = (CORNER_RADIUS * scale).round().max(0.0) as i32;
        let glyph_height = measure_glyph_height(font);
        let line_height = (style.candidate_size * LINE_HEIGHT_RATIO * scale).round() as i32;
        let text_height = line_height.max(glyph_height).max(1);
        Self {
            style: style.clone(),
            scale,
            padding,
            row_gap,
            text_inset,
            radius,
            text_height,
            glyph_height,
            font,
        }
    }

    pub(super) fn row_height(&self) -> i32 {
        self.text_height + self.row_gap * 2
    }

    /// 菜单项文字宽度（物理像素）。
    pub(super) fn text_width(&self, text: &str) -> i32 {
        let screen = unsafe { GetDC(None) };
        if screen.is_invalid() {
            return 0;
        }
        let previous = unsafe { SelectObject(screen, self.font.into()) };
        let wide = utf16(text);
        let mut size = SIZE::default();
        let ok = unsafe { GetTextExtentPoint32W(screen, &wide, &mut size) }.as_bool();
        unsafe {
            let _ = SelectObject(screen, previous);
            ReleaseDC(None, screen);
        }
        if ok { size.cx } else { 0 }
    }
}

impl Drop for MenuResources {
    fn drop(&mut self) {
        let _ = unsafe { DeleteObject(self.font.into()) };
    }
}

/// 菜单版面的物理像素几何。
#[derive(Clone, Copy, Debug)]
pub(super) struct MenuLayout {
    pub(super) content_width: i32,
    pub(super) content_height: i32,
    pub(super) rows: usize,
    pub(super) padding: i32,
    pub(super) row_height: i32,
    pub(super) row_gap: i32,
    pub(super) text_x: i32,
    pub(super) text_height: i32,
    pub(super) glyph_height: i32,
    pub(super) radius: i32,
    pub(super) margin: i32,
    pub(super) scale: f32,
}

impl MenuLayout {
    /// 按各项文字宽度量版面：宽度随最长项撑开，至少 160 逻辑像素，行高对齐候选字号。
    pub(super) fn new(resources: &MenuResources, text_widths: &[i32]) -> Self {
        let max_width = text_widths.iter().copied().max().unwrap_or(0);
        let text_x = resources.padding + resources.text_inset;
        let min_width = (MIN_WIDTH * resources.scale).round() as i32;
        let content_width = (text_x + max_width + resources.padding).max(min_width);
        let row_height = resources.row_height();
        let content_height = resources.padding * 2 + row_height * ITEMS.len() as i32;
        let margin = (SHADOW_MARGIN * resources.scale).round() as i32;
        Self {
            content_width,
            content_height,
            rows: ITEMS.len(),
            padding: resources.padding,
            row_height,
            row_gap: resources.row_gap,
            text_x,
            text_height: resources.text_height,
            glyph_height: resources.glyph_height,
            radius: resources.radius,
            margin,
            scale: resources.scale,
        }
    }

    /// 第 `row` 行的高亮矩形（内容区坐标，物理像素）。
    pub(super) fn row_rect(&self, row: usize) -> RECT {
        let top = self.padding + self.row_height * row as i32;
        RECT {
            left: self.padding / 2,
            top,
            right: self.content_width - self.padding / 2,
            bottom: top + self.row_height,
        }
    }

    /// 内容区坐标 `(x, y)` 落在第几行上。
    pub(super) fn row_at(&self, x: i32, y: i32) -> Option<usize> {
        if x < 0 || x >= self.content_width || y < self.padding {
            return None;
        }
        let row = ((y - self.padding) / self.row_height) as usize;
        (row < self.rows).then_some(row)
    }

    /// 客户区坐标是否落在面板内容区里（阴影留白不算）。
    pub(super) fn content_hit(&self, client_x: i32, client_y: i32) -> bool {
        let x = client_x - self.margin;
        let y = client_y - self.margin;
        x >= 0 && x < self.content_width && y >= 0 && y < self.content_height
    }
}

/// 画一帧并贴到分层窗口；`content_pos` 是内容区左上角的屏幕坐标，`highlight` 用内容区坐标。
pub(super) fn paint(
    hwnd: HWND,
    content_pos: (i32, i32),
    resources: &MenuResources,
    layout: &MenuLayout,
    hovered: Option<usize>,
    highlight: Option<RECT>,
) -> Result<()> {
    let total_width = layout.content_width + layout.margin * 2;
    let total_height = layout.content_height + layout.margin * 2;
    let mut canvas = Canvas::new(total_width, total_height)?;
    let hdc = canvas.dc();
    let style = &resources.style;
    let paper = style.background;
    let highlight_fill = over(style.highlight, paper);
    unsafe {
        SetBkMode(hdc, TRANSPARENT);
    }
    // 整张先铺底色，圆角外和阴影区域最后按像素重算 alpha。
    fill_rect(
        hdc,
        RECT {
            left: 0,
            top: 0,
            right: total_width,
            bottom: total_height,
        },
        paper,
    );
    if let Some(rect) = highlight {
        let rect = RECT {
            left: rect.left + layout.margin,
            top: rect.top + layout.margin,
            right: rect.right + layout.margin,
            bottom: rect.bottom + layout.margin,
        };
        canvas::fill_round_rect(
            hdc,
            (rect.left, rect.top, rect.right, rect.bottom),
            rgb(highlight_fill),
            layout.radius / 2,
        );
    }
    let previous = unsafe { SelectObject(hdc, resources.font.into()) };
    for (index, item) in ITEMS.iter().enumerate() {
        let color = if item.action.is_none() {
            over(style.badge, paper)
        } else if hovered == Some(index) {
            over(style.highlight_text, highlight_fill)
        } else {
            over(style.text, paper)
        };
        unsafe {
            SetTextColor(hdc, rgb(color));
        }
        let wide = utf16(item.label);
        let row_top = layout.margin + layout.padding + layout.row_height * index as i32;
        let y = row_top + layout.row_gap + (layout.text_height - layout.glyph_height).max(0) / 2;
        let _ = unsafe { TextOutW(hdc, layout.margin + layout.text_x, y, &wide) };
    }
    unsafe {
        let _ = SelectObject(hdc, previous);
    }
    // GDI 画完再刷一次，保证阴影 / alpha 阶段读到的是最终像素。
    let _ = unsafe { GdiFlush() };
    finish_alpha(&mut canvas, layout);
    canvas::present(
        hwnd,
        &canvas,
        (content_pos.0 - layout.margin, content_pos.1 - layout.margin),
    )
}

/// 按圆角矩形覆盖度设置面板 alpha，并在面板外补柔和阴影（三遍盒式模糊近似高斯）。
fn finish_alpha(canvas: &mut Canvas, layout: &MenuLayout) {
    let width = (layout.content_width + layout.margin * 2) as usize;
    let height = (layout.content_height + layout.margin * 2) as usize;
    let margin = layout.margin as f32;
    let left = margin;
    let top = margin;
    let right = margin + layout.content_width as f32;
    let bottom = margin + layout.content_height as f32;
    let radius = layout.radius as f32;
    let shadow_left = left;
    let shadow_top = top + SHADOW_OFFSET_Y * layout.scale;
    let shadow_right = right;
    let shadow_bottom = bottom + SHADOW_OFFSET_Y * layout.scale;
    let mut mask = vec![0u8; width * height];
    for y in 0..height {
        for x in 0..width {
            let coverage = rounded_coverage(
                x as f32 + 0.5,
                y as f32 + 0.5,
                shadow_left,
                shadow_top,
                shadow_right,
                shadow_bottom,
                radius,
            );
            mask[y * width + x] = (coverage * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
    let blur_radius = ((SHADOW_BLUR * layout.scale / 2.0).round() as usize).max(1);
    for _ in 0..3 {
        box_blur_horizontal(&mut mask, width, height, blur_radius);
        box_blur_vertical(&mut mask, width, height, blur_radius);
    }
    let pixels = canvas.pixels_mut();
    for y in 0..height {
        for x in 0..width {
            let index = y * width + x;
            let coverage = rounded_coverage(
                x as f32 + 0.5,
                y as f32 + 0.5,
                left,
                top,
                right,
                bottom,
                radius,
            );
            let shadow = f32::from(mask[index]) / 255.0 * (SHADOW_ALPHA as f32 / 255.0);
            let alpha = coverage + shadow * (1.0 - coverage);
            let alpha = (alpha * 255.0).round().clamp(0.0, 255.0) as u8;
            let panel = (coverage * 255.0).round().clamp(0.0, 255.0) as u32;
            let pixel = &mut pixels[index * 4..index * 4 + 4];
            for channel in &mut pixel[..3] {
                *channel = (u32::from(*channel) * panel / 255) as u8;
            }
            pixel[3] = alpha;
        }
    }
}

/// 点 `(x, y)` 落在圆角矩形里的覆盖度（0 全外、1 全内），圆角弧线上有抗锯齿过渡。
fn rounded_coverage(
    x: f32,
    y: f32,
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    radius: f32,
) -> f32 {
    if x < left || y < top || x > right || y > bottom {
        return 0.0;
    }
    let radius = radius
        .min((right - left) / 2.0)
        .min((bottom - top) / 2.0)
        .max(0.0);
    if radius <= 0.0 {
        return 1.0;
    }
    let cx = if x < left + radius {
        left + radius
    } else if x > right - radius {
        right - radius
    } else {
        x
    };
    let cy = if y < top + radius {
        top + radius
    } else if y > bottom - radius {
        bottom - radius
    } else {
        y
    };
    if cx == x && cy == y {
        return 1.0;
    }
    let distance = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt();
    (radius - distance + 0.5).clamp(0.0, 1.0)
}

fn box_blur_horizontal(data: &mut [u8], width: usize, height: usize, radius: usize) {
    let mut row_buf = vec![0u8; width];
    for row in 0..height {
        let line = &data[row * width..(row + 1) * width];
        box_blur_line(line, &mut row_buf, radius);
        data[row * width..(row + 1) * width].copy_from_slice(&row_buf);
    }
}

fn box_blur_vertical(data: &mut [u8], width: usize, height: usize, radius: usize) {
    let mut column = vec![0u8; height];
    let mut blurred = vec![0u8; height];
    for col in 0..width {
        for row in 0..height {
            column[row] = data[row * width + col];
        }
        box_blur_line(&column, &mut blurred, radius);
        for row in 0..height {
            data[row * width + col] = blurred[row];
        }
    }
}

/// 一维盒式模糊，窗口 `2r + 1`，边界外当 0；滑动窗口 O(n)。
fn box_blur_line(src: &[u8], dst: &mut [u8], radius: usize) {
    let n = src.len();
    let window = (2 * radius + 1) as u32;
    let mut sum: u32 = src.iter().take(radius + 1).map(|&v| u32::from(v)).sum();
    for i in 0..n {
        dst[i] = ((sum + window / 2) / window) as u8;
        if i + radius + 1 < n {
            sum += u32::from(src[i + radius + 1]);
        }
        if i >= radius {
            sum -= u32::from(src[i - radius]);
        }
    }
}

/// 把 `0xAARRGGBB` 的 RGB 混到底色上（GDI 只认不透明 RGB）。
fn over(argb: u32, base: u32) -> u32 {
    let alpha = (argb >> 24) & 0xFF;
    let fg = argb & 0x00FF_FFFF;
    if alpha == 0xFF {
        return 0xFF00_0000 | fg;
    }
    let bg = base & 0x00FF_FFFF;
    if alpha == 0 {
        return 0xFF00_0000 | bg;
    }
    let mix = |shift: u32| {
        let front = (fg >> shift) & 0xFF;
        let back = (bg >> shift) & 0xFF;
        (front * alpha + back * (255 - alpha)) / 255
    };
    0xFF00_0000 | (mix(16) << 16) | (mix(8) << 8) | mix(0)
}

fn rgb(argb: u32) -> COLORREF {
    let r = (argb >> 16) & 0xFF;
    let g = (argb >> 8) & 0xFF;
    let b = argb & 0xFF;
    COLORREF(r | (g << 8) | (b << 16))
}

fn fill_rect(hdc: HDC, rect: RECT, argb: u32) {
    let brush = unsafe { CreateSolidBrush(rgb(argb)) };
    unsafe {
        FillRect(hdc, &rect, brush);
        let _ = DeleteObject(brush.into());
    }
}

fn measure_glyph_height(font: HFONT) -> i32 {
    let screen = unsafe { GetDC(None) };
    if screen.is_invalid() {
        return 16;
    }
    let previous = unsafe { SelectObject(screen, font.into()) };
    let mut metrics = TEXTMETRICW::default();
    let ok = unsafe { GetTextMetricsW(screen, &mut metrics) }.as_bool();
    unsafe {
        let _ = SelectObject(screen, previous);
        ReleaseDC(None, screen);
    }
    if ok { metrics.tmHeight.max(1) } else { 16 }
}

fn make_font(height: i32, weight: i32, family: &str) -> HFONT {
    let family = family.trim();
    let family = if family.is_empty() {
        DEFAULT_FACE
    } else {
        family
    };
    let face: Vec<u16> = family.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        CreateFontW(
            height,
            0,
            0,
            0,
            weight,
            u32::from(false),
            0,
            0,
            DEFAULT_CHARSET,
            OUT_TT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            VARIABLE_PITCH.0 as u32 | FF_DONTCARE.0 as u32,
            PCWSTR(face.as_ptr()),
        )
    }
}

fn utf16(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

#[cfg(test)]
mod tests {
    use super::{MenuLayout, MenuResources, box_blur_line, over, rgb, rounded_coverage};
    use cloudime_platform::protocol::CandidateStyle;

    fn layout(widths: &[i32]) -> (MenuResources, MenuLayout) {
        let resources = MenuResources::new(&CandidateStyle::default(), 96);
        let layout = MenuLayout::new(&resources, widths);
        (resources, layout)
    }

    /// 行 / 高亮矩形照竖排候选窗口：内边距一半到另一边一半，行高含上下留白。
    #[test]
    fn layout_matches_vertical_candidate_spacing() {
        let (resources, layout) = layout(&[60, 30, 80, 100]);
        let padding = resources.padding;
        assert_eq!(padding, 8);
        assert_eq!(resources.row_gap, 4);
        let row_height = resources.row_height();
        assert_eq!(row_height, resources.text_height + 8);
        let first = layout.row_rect(0);
        assert_eq!(first.left, 4);
        assert_eq!(first.right, layout.content_width - 4);
        assert_eq!(first.top, 8);
        assert_eq!(first.bottom, 8 + row_height);
        assert_eq!(layout.content_height, 16 + row_height * 4);
        assert!(layout.content_width >= 160, "菜单至少 160 逻辑像素宽");
    }

    #[test]
    fn body_points_hit_rows_and_padding_does_not() {
        let (resources, layout) = layout(&[100]);
        let row_height = resources.row_height();
        assert_eq!(layout.row_at(20, 8), Some(0));
        assert_eq!(layout.row_at(20, 8 + row_height - 1), Some(0));
        assert_eq!(layout.row_at(20, 8 + row_height), Some(1));
        assert_eq!(layout.row_at(20, 7), None);
        assert_eq!(layout.row_at(20, 8 + row_height * 4), None);
        assert!(layout.content_hit(layout.margin + 1, layout.margin + 1));
        assert!(!layout.content_hit(layout.margin - 1, layout.margin + 1));
    }

    #[test]
    fn shadow_blur_spreads_and_keeps_edges_transparent() {
        let mut mask = [0u8, 0, 255, 0, 0];
        let mut out = [0u8; 5];
        box_blur_line(&mask, &mut out, 1);
        assert_eq!(out, [0, 85, 85, 85, 0]);
        mask.fill(0);
        assert!(
            rounded_coverage(10.0, 10.0, 0.0, 0.0, 100.0, 100.0, 8.0) == 1.0,
            "内部全不透明"
        );
        assert_eq!(
            rounded_coverage(-1.0, 10.0, 0.0, 0.0, 100.0, 100.0, 8.0),
            0.0
        );
    }

    #[test]
    fn argb_low_bytes_become_colorref_and_blend_over_base() {
        assert_eq!(
            rgb(0xFF33_CCFF),
            windows::Win32::Foundation::COLORREF(0x00FF_CC33)
        );
        assert_eq!(over(0xFF33_CCFF, 0xFFFF_FFFF), 0xFF33_CCFF);
        assert_eq!(over(0x80FF_FFFF, 0xFF00_0000), 0xFF80_8080);
    }
}
