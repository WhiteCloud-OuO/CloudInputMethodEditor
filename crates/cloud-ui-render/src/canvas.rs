//! 位图画布：tiny-skia `Pixmap` 之上的几个填充原语，加字形位图的逐像素 source-over 混合。坐标一律是像素、左上角原点。

use tiny_skia::{
    BlendMode, FillRule, Mask, Paint, Path, PathBuilder, Pixmap, PremultipliedColorU8, Rect,
    Transform,
};

use crate::color::{Color, mul_u8, premultiply};
use crate::error::RenderError;

pub(crate) struct Canvas {
    /// 预乘 RGBA。
    pixmap: Pixmap,

    /// 内容裁剪矩形（像素）；`None` = 不裁剪。阴影 / 背景在设置它之前画，不受影响。
    clip: Option<Rect>,

    /// 裁剪用的覆盖率遮罩；第一次画路径 / SVG / 图像时才生成。
    clip_mask: Option<Mask>,
}

impl Canvas {
    pub(crate) fn new(width: u32, height: u32) -> Result<Self, RenderError> {
        Pixmap::new(width, height)
            .map(|pixmap| Self {
                pixmap,
                clip: None,
                clip_mask: None,
            })
            .ok_or(RenderError::InvalidSize { width, height })
    }

    pub(crate) fn width(&self) -> u32 {
        self.pixmap.width()
    }

    pub(crate) fn height(&self) -> u32 {
        self.pixmap.height()
    }

    pub(crate) fn into_pixmap(self) -> Pixmap {
        self.pixmap
    }

    /// 把后续内容裁剪到 `(x, y, width, height)`（像素）；背景 / 阴影已经画过的部分不受影响。
    pub(crate) fn set_clip(&mut self, x: f32, y: f32, width: f32, height: f32) {
        let right = (x + width).min(self.pixmap.width() as f32);
        let bottom = (y + height).min(self.pixmap.height() as f32);
        let left = x.max(0.0);
        let top = y.max(0.0);
        if left <= 0.0
            && top <= 0.0
            && right >= self.pixmap.width() as f32
            && bottom >= self.pixmap.height() as f32
        {
            // 内容区就是整张位图：不需要裁剪，避免白付一层遮罩合成。
            self.clip = None;
            self.clip_mask = None;
            return;
        }
        if right <= left || bottom <= top {
            self.clip = Some(Rect::from_ltrb(left, top, left, top).expect("矩形"));
            self.clip_mask = None;
            return;
        }
        let Some(rect) = Rect::from_ltrb(left, top, right, bottom) else {
            return;
        };
        self.clip = Some(rect);
        self.clip_mask = None;
    }

    /// 生成裁剪遮罩（只在第一次需要时）。
    fn ensure_clip_mask(&mut self) {
        if self.clip_mask.is_some() {
            return;
        }
        let Some(clip) = self.clip else {
            return;
        };
        let Some(mut mask) = Mask::new(self.pixmap.width(), self.pixmap.height()) else {
            return;
        };
        let path = PathBuilder::from_rect(clip);
        mask.fill_path(&path, FillRule::Winding, false, Transform::identity());
        self.clip_mask = Some(mask);
    }

    /// 裁剪矩形的整数像素边界（用于逐像素混合）。
    fn clip_px(&self) -> (i32, i32, i32, i32) {
        match self.clip {
            Some(clip) => (
                clip.left().floor() as i32,
                clip.top().floor() as i32,
                clip.right().ceil() as i32,
                clip.bottom().ceil() as i32,
            ),
            None => (
                0,
                0,
                self.pixmap.width() as i32,
                self.pixmap.height() as i32,
            ),
        }
    }
    pub(crate) fn fill_rect(&mut self, x: f32, y: f32, width: f32, height: f32, color: Color) {
        let Some(rect) = snap_rect(x, y, width, height) else {
            return;
        };
        self.ensure_clip_mask();
        let mask = self.clip_mask.as_ref();
        self.pixmap.fill_rect(
            rect,
            &paint(color, BlendMode::SourceOver),
            Transform::identity(),
            mask,
        );
    }

    /// 设备像素对齐的矩形：关掉 anti-alias，坐标先由调用方取整。
    pub(crate) fn fill_rect_crisp(
        &mut self,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        color: Color,
    ) {
        let Some(rect) = Rect::from_xywh(x, y, width, height) else {
            return;
        };
        let mut paint = paint(color, BlendMode::SourceOver);
        paint.anti_alias = false;
        self.ensure_clip_mask();
        let mask = self.clip_mask.as_ref();
        self.pixmap
            .fill_rect(rect, &paint, Transform::identity(), mask);
    }

    pub(crate) fn fill_round_rect(
        &mut self,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        radius: f32,
        color: Color,
    ) {
        let Some(rect) = snap_rect(x, y, width, height) else {
            return;
        };
        if let Some(path) = round_rect(rect.x(), rect.y(), rect.width(), rect.height(), radius) {
            self.fill_path(&path, color, BlendMode::SourceOver);
        }
    }

    /// 圆角矩形描边（线宽 `thickness` 像素，居中对齐在像素边界内侧）。
    pub(crate) fn stroke_round_rect(
        &mut self,
        rect: Rect,
        radius: f32,
        thickness: f32,
        color: Color,
    ) {
        let Some(outer) = snap_rect(rect.x(), rect.y(), rect.width(), rect.height()) else {
            return;
        };
        // 1 点线在 125% 下会铺成 1.25 像素、边缘模糊；线宽取整至少 1 像素，
        // 路径再往里缩半个线宽，直线边正好盖住整像素。
        let thickness = thickness.max(1.0).round();
        let outer = Rect::from_xywh(
            outer.x() + thickness * 0.5,
            outer.y() + thickness * 0.5,
            (outer.width() - thickness).max(0.0),
            (outer.height() - thickness).max(0.0),
        )
        .unwrap_or(outer);
        let radius = (radius - thickness * 0.5).max(0.0);
        let Some(path) = round_rect(outer.x(), outer.y(), outer.width(), outer.height(), radius)
        else {
            return;
        };
        let stroke = tiny_skia::Stroke {
            width: thickness,
            ..tiny_skia::Stroke::default()
        };
        self.ensure_clip_mask();
        let mask = self.clip_mask.as_ref();
        self.pixmap.stroke_path(
            &path,
            &paint(color, BlendMode::SourceOver),
            &stroke,
            Transform::identity(),
            mask,
        );
    }

    pub(crate) fn fill_path(&mut self, path: &Path, color: Color, blend: BlendMode) {
        self.ensure_clip_mask();
        let mask = self.clip_mask.as_ref();
        self.pixmap.fill_path(
            path,
            &paint(color, blend),
            FillRule::Winding,
            Transform::identity(),
            mask,
        );
    }

    /// 一条粗 `thickness` 的线（任意角度）：拿一个细长的四边形填出来，带抗锯齿。
    pub(crate) fn line(&mut self, from: (f32, f32), to: (f32, f32), thickness: f32, color: Color) {
        let (x1, y1) = from;
        let (x2, y2) = to;
        let half = (thickness / 2.0).max(0.0);
        let (dx, dy) = (x2 - x1, y2 - y1);
        let length = (dx * dx + dy * dy).sqrt();
        if length <= f32::EPSILON || half <= 0.0 {
            return;
        }
        let (nx, ny) = (-dy / length * half, dx / length * half);
        let mut builder = PathBuilder::new();
        builder.move_to(x1 + nx, y1 + ny);
        builder.line_to(x2 + nx, y2 + ny);
        builder.line_to(x2 - nx, y2 - ny);
        builder.line_to(x1 - nx, y1 - ny);
        builder.close();
        if let Some(path) = builder.finish() {
            self.fill_path(&path, color, BlendMode::SourceOver);
        }
    }

    /// 圆：四段三次贝塞尔近似（控制点系数与圆角矩形同一套）。
    pub(crate) fn circle(&mut self, cx: f32, cy: f32, radius: f32, color: Color) {
        if radius <= 0.0 {
            return;
        }
        const KAPPA: f32 = 0.552_284_8;
        let k = radius * KAPPA;
        let mut builder = PathBuilder::new();
        builder.move_to(cx + radius, cy);
        builder.cubic_to(cx + radius, cy + k, cx + k, cy + radius, cx, cy + radius);
        builder.cubic_to(cx - k, cy + radius, cx - radius, cy + k, cx - radius, cy);
        builder.cubic_to(cx - radius, cy - k, cx - k, cy - radius, cx, cy - radius);
        builder.cubic_to(cx + k, cy - radius, cx + radius, cy - k, cx + radius, cy);
        builder.close();
        if let Some(path) = builder.finish() {
            self.fill_path(&path, color, BlendMode::SourceOver);
        }
    }

    /// 底下的位图（图像元素要往上画）。
    pub(crate) fn pixmap_mut(&mut self) -> &mut Pixmap {
        &mut self.pixmap
    }

    /// 画一张缩放图像；受内容裁剪约束。
    pub(crate) fn draw_image(&mut self, image: &Pixmap, x: f32, y: f32, width: f32, height: f32) {
        self.ensure_clip_mask();
        let mask = self.clip_mask.as_ref();
        crate::image::draw_image_masked(&mut self.pixmap, image, x, y, width, height, mask);
    }
    /// 把另一张位图整张叠上来（左上角对齐到 `(x, y)`）。
    pub(crate) fn blend_pixmap(&mut self, x: i32, y: i32, other: &Pixmap) {
        let width = other.width();
        for (i, pixel) in other.pixels().iter().enumerate() {
            if pixel.alpha() == 0 {
                continue;
            }
            let px = x + (i as u32 % width) as i32;
            let py = y + (i as u32 / width) as i32;
            self.blend_pixel(px, py, *pixel);
        }
    }

    pub(crate) fn blend_pixmap_opacity(&mut self, x: i32, y: i32, other: &Pixmap, opacity: u8) {
        if opacity == 255 {
            self.blend_pixmap(x, y, other);
            return;
        }
        if opacity == 0 {
            return;
        }
        let width = other.width();
        let scale = opacity as u32;
        for (i, pixel) in other.pixels().iter().enumerate() {
            let alpha = (pixel.alpha() as u32 * scale / 255) as u8;
            if alpha == 0 {
                continue;
            }
            let scaled = PremultipliedColorU8::from_rgba(
                (pixel.red() as u32 * scale / 255) as u8,
                (pixel.green() as u32 * scale / 255) as u8,
                (pixel.blue() as u32 * scale / 255) as u8,
                alpha,
            );
            let Some(scaled) = scaled else {
                continue;
            };
            let px = x + (i as u32 % width) as i32;
            let py = y + (i as u32 / width) as i32;
            self.blend_pixel(px, py, scaled);
        }
    }

    /// 8 位覆盖率遮罩（普通字形）按颜色叠上来。
    ///
    /// 字形合成是文字那条路的热点：先按覆盖率把颜色**预乘成一张 256 项的表**（每像素少 4 次乘法），
    /// 再把矩形裁到画布内、按行切片逐像素叠 —— 不再每像素判一次边界。
    pub(crate) fn blend_mask(
        &mut self,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        data: &[u8],
        color: Color,
    ) {
        if width == 0 || height == 0 || data.len() < (width * height) as usize {
            return;
        }
        let mut coverage_lut = [PremultipliedColorU8::TRANSPARENT; 256];
        for (coverage, slot) in coverage_lut.iter_mut().enumerate().skip(1) {
            *slot = color.premultiplied(coverage as u8);
        }
        let canvas_width = self.pixmap.width() as i32;
        let canvas_height = self.pixmap.height() as i32;
        let (clip_left, clip_top, clip_right, clip_bottom) = self.clip_px();
        let left = x.max(0).max(clip_left);
        let top = y.max(0).max(clip_top);
        let right = (x + width as i32).min(canvas_width).min(clip_right);
        let bottom = (y + height as i32).min(canvas_height).min(clip_bottom);
        if right <= left || bottom <= top {
            return;
        }
        let (visible_width, visible_height) = ((right - left) as usize, (bottom - top) as usize);
        let mask_left = (left - x) as usize;
        let first_mask_row = (top - y) as usize;
        for row in 0..visible_height {
            let mask_start = (first_mask_row + row) * width as usize + mask_left;
            let mask_row = &data[mask_start..mask_start + visible_width];
            let pixel_start = (top as usize + row) * canvas_width as usize + left as usize;
            let pixels = &mut self.pixmap.pixels_mut()[pixel_start..pixel_start + visible_width];
            for (dst, &coverage) in pixels.iter_mut().zip(mask_row) {
                if coverage == 0 {
                    continue;
                }
                blend_over(dst, coverage_lut[coverage as usize]);
            }
        }
    }

    /// 直通 RGBA 位图（彩色 emoji）叠上来。
    pub(crate) fn blend_rgba(&mut self, x: i32, y: i32, width: u32, height: u32, data: &[u8]) {
        for (i, px) in data.as_chunks::<4>().0.iter().enumerate() {
            if px[3] == 0 {
                continue;
            }
            let col = (i as u32 % width) as i32;
            let row = (i as u32 / width) as i32;
            if row >= height as i32 {
                return;
            }
            self.blend_pixel(x + col, y + row, premultiply(px[0], px[1], px[2], px[3]));
        }
    }

    /// source-over：`dst = src + dst × (1 − src.a)`。
    fn blend_pixel(&mut self, x: i32, y: i32, src: PremultipliedColorU8) {
        if x < 0 || y < 0 || x >= self.pixmap.width() as i32 || y >= self.pixmap.height() as i32 {
            return;
        }
        if let Some(clip) = self.clip
            && ((x as f32) < clip.left()
                || (y as f32) < clip.top()
                || (x as f32) >= clip.right()
                || (y as f32) >= clip.bottom())
        {
            return;
        }
        let index = y as usize * self.pixmap.width() as usize + x as usize;
        blend_over(&mut self.pixmap.pixels_mut()[index], src);
    }
}

/// source-over 的单像素合成：`dst = src + dst × (1 − src.a)`（预乘 RGBA）。
fn blend_over(dst: &mut PremultipliedColorU8, src: PremultipliedColorU8) {
    let inverse = 255 - src.alpha();
    let alpha = src.alpha().saturating_add(mul_u8(dst.alpha(), inverse));
    let channel = |source: u8, back: u8| source.saturating_add(mul_u8(back, inverse)).min(alpha);
    if let Some(out) = PremultipliedColorU8::from_rgba(
        channel(src.red(), dst.red()),
        channel(src.green(), dst.green()),
        channel(src.blue(), dst.blue()),
        alpha,
    ) {
        *dst = out;
    }
}

fn paint(color: Color, blend: BlendMode) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color(color.to_skia());
    paint.anti_alias = true;
    paint.blend_mode = blend;
    paint
}

/// 把设备像素矩形四边吸附到整像素；边界落在像素边界上，填充 / 描边不会糊成半像素。
///
/// 四边分别取整而不是只取整原点与长度：相邻两块共享同一条边时仍落在同一像素上，
/// 不会因为各自取整留出 1 像素的缝或重叠。
pub(crate) fn snap_rect(x: f32, y: f32, width: f32, height: f32) -> Option<Rect> {
    let left = x.round();
    let top = y.round();
    let right = (x + width).round().max(left);
    let bottom = (y + height).round().max(top);
    Rect::from_xywh(left, top, (right - left).max(0.0), (bottom - top).max(0.0))
}

/// 圆角矩形路径；圆角用三次贝塞尔近似四分之一圆。
pub(crate) fn round_rect(x: f32, y: f32, width: f32, height: f32, radius: f32) -> Option<Path> {
    let r = radius.min(width / 2.0).min(height / 2.0).max(0.0);
    if r <= 0.0 {
        return Rect::from_xywh(x, y, width, height).map(PathBuilder::from_rect);
    }
    // 四分之一圆的贝塞尔控制点系数
    const KAPPA: f32 = 0.552_284_8;
    let k = r * KAPPA;
    let (right, bottom) = (x + width, y + height);
    let mut path = PathBuilder::new();
    path.move_to(x + r, y);
    path.line_to(right - r, y);
    path.cubic_to(right - r + k, y, right, y + r - k, right, y + r);
    path.line_to(right, bottom - r);
    path.cubic_to(
        right,
        bottom - r + k,
        right - r + k,
        bottom,
        right - r,
        bottom,
    );
    path.line_to(x + r, bottom);
    path.cubic_to(x + r - k, bottom, x, bottom - r + k, x, bottom - r);
    path.line_to(x, y + r);
    path.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    path.close();
    path.finish()
}

/// 生成一张 `width × height` 的预乘 RGBA 位图，只画一个 `color` 的圆角矩形，其余透明。
///
/// 窗口蒙版用它做逐像素 alpha：圆角和窗口背景用同一套 tiny-skia 几何，
/// 不会像 `SetWindowRgn` 的硬区域那样在圆角边缘漏出未覆盖的像素。
pub fn rounded_rect_pixmap(width: u32, height: u32, radius: f32, color: Color) -> Option<Pixmap> {
    let mut canvas = Canvas::new(width, height).ok()?;
    canvas.fill_round_rect(0.0, 0.0, width as f32, height as f32, radius, color);
    Some(canvas.into_pixmap())
}

/// HSV 色盘位图：角度 = 色相，半径 = 饱和度，明度固定 1；圆外透明。
pub fn hsv_wheel_pixmap(size: u32) -> Option<Pixmap> {
    let mut pixmap = Pixmap::new(size, size)?;
    let radius = size as f32 * 0.5;
    let pixels = pixmap.pixels_mut();
    for y in 0..size {
        for x in 0..size {
            let dx = x as f32 + 0.5 - radius;
            let dy = y as f32 + 0.5 - radius;
            let distance = (dx * dx + dy * dy).sqrt();
            if distance >= radius {
                continue;
            }
            let hue = dy.atan2(dx).rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU;
            let saturation = (distance / radius).clamp(0.0, 1.0);
            let (r, g, b) = hsv_to_rgb(hue, saturation, 1.0);
            // 边缘留 1 像素羽化，避免圆盘锯齿。
            let alpha = ((radius - distance).min(1.0) * 255.0).round() as u8;
            let scale = f32::from(alpha) / 255.0;
            let index = (y * size + x) as usize;
            pixels[index] = PremultipliedColorU8::from_rgba(
                (f32::from(r) * scale).round() as u8,
                (f32::from(g) * scale).round() as u8,
                (f32::from(b) * scale).round() as u8,
                alpha,
            )?;
        }
    }
    Some(pixmap)
}

/// 白 / 淡灰交替的透明栅格，圆角外透明；颜色预览的底色用。
pub fn checkerboard_pixmap(width: u32, height: u32, radius: f32, cell: u32) -> Option<Pixmap> {
    let mut pixmap = Pixmap::new(width, height)?;
    {
        let cell = cell.max(1);
        let pixels = pixmap.pixels_mut();
        for y in 0..height {
            for x in 0..width {
                let light = ((x / cell) + (y / cell)).is_multiple_of(2);
                let value = if light { 255 } else { 228 };
                let index = (y * width + x) as usize;
                pixels[index] = PremultipliedColorU8::from_rgba(value, value, value, 255)?;
            }
        }
    }
    if let Some(path) = rounded_rect_path(width as f32, height as f32, radius)
        && let Some(mut mask) = Mask::new(width, height)
    {
        mask.fill_path(&path, FillRule::Winding, true, Transform::identity());
        pixmap.apply_mask(&mask);
    }
    Some(pixmap)
}

fn hsv_to_rgb(hue: f32, saturation: f32, value: f32) -> (u8, u8, u8) {
    let h = hue.rem_euclid(1.0) * 6.0;
    let sector = h.floor() as i32;
    let f = h - sector as f32;
    let p = value * (1.0 - saturation);
    let q = value * (1.0 - saturation * f);
    let t = value * (1.0 - saturation * (1.0 - f));
    let (r, g, b) = match sector.rem_euclid(6) {
        0 => (value, t, p),
        1 => (q, value, p),
        2 => (p, value, t),
        3 => (p, q, value),
        4 => (t, p, value),
        _ => (value, p, q),
    };
    (
        (r * 255.0).round() as u8,
        (g * 255.0).round() as u8,
        (b * 255.0).round() as u8,
    )
}

fn rounded_rect_path(width: f32, height: f32, radius: f32) -> Option<Path> {
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let r = radius.clamp(0.0, width.min(height) * 0.5);
    let mut builder = PathBuilder::new();
    if r <= 0.0 {
        builder.move_to(0.0, 0.0);
        builder.line_to(width, 0.0);
        builder.line_to(width, height);
        builder.line_to(0.0, height);
        builder.close();
        return builder.finish();
    }
    let k = 0.552_284_8 * r;
    builder.move_to(r, 0.0);
    builder.line_to(width - r, 0.0);
    builder.cubic_to(width - r + k, 0.0, width, r - k, width, r);
    builder.line_to(width, height - r);
    builder.cubic_to(
        width,
        height - r + k,
        width - r + k,
        height,
        width - r,
        height,
    );
    builder.line_to(r, height);
    builder.cubic_to(r - k, height, 0.0, height - r + k, 0.0, height - r);
    builder.line_to(0.0, r);
    builder.cubic_to(0.0, r - k, r - k, 0.0, r, 0.0);
    builder.close();
    builder.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blends_source_over_and_clips_to_bounds() {
        let mut canvas = Canvas::new(2, 1).unwrap();
        canvas.fill_rect(0.0, 0.0, 2.0, 1.0, Color::rgb(0, 0, 255));
        canvas.blend_mask(0, 0, 1, 1, &[255], Color::rgb(255, 0, 0));
        canvas.blend_mask(5, 5, 1, 1, &[255], Color::rgb(255, 0, 0));
        let pixmap = canvas.into_pixmap();
        let red = pixmap.pixel(0, 0).unwrap();
        assert_eq!((red.red(), red.blue(), red.alpha()), (255, 0, 255));
        let blue = pixmap.pixel(1, 0).unwrap();
        assert_eq!((blue.red(), blue.blue()), (0, 255));
    }

    #[test]
    fn half_alpha_over_white_lightens() {
        let mut canvas = Canvas::new(1, 1).unwrap();
        canvas.fill_rect(0.0, 0.0, 1.0, 1.0, Color::rgb(255, 255, 255));
        canvas.blend_mask(0, 0, 1, 1, &[255], Color::gray(0, 128));
        let px = canvas.into_pixmap().pixel(0, 0).unwrap();
        assert_eq!(px.alpha(), 255);
        assert!((px.red() as i32 - 127).abs() <= 1, "got {}", px.red());
    }

    #[test]
    fn opacity_blend_fades_a_layer() {
        let mut base = Canvas::new(1, 1).unwrap();
        base.fill_rect(0.0, 0.0, 1.0, 1.0, Color::rgb(255, 255, 255));
        let mut layer = Canvas::new(1, 1).unwrap();
        layer.fill_rect(0.0, 0.0, 1.0, 1.0, Color::rgb(255, 0, 0));
        base.blend_pixmap_opacity(0, 0, &layer.into_pixmap(), 128);
        let px = base.into_pixmap().pixel(0, 0).unwrap();
        assert_eq!(px.alpha(), 255);
        assert_eq!(px.red(), 255);
        assert!((px.green() as i32 - 127).abs() <= 1, "got {}", px.green());
    }

    #[test]
    fn fill_rect_snaps_fractional_edges_to_whole_pixels() {
        let mut canvas = Canvas::new(10, 10).unwrap();
        canvas.fill_rect(1.4, 2.6, 3.2, 4.4, Color::rgb(0, 0, 0));
        let pixmap = canvas.into_pixmap();
        let alpha_at = |x: u32, y: u32| pixmap.pixel(x, y).unwrap().alpha();
        // 四边取整后是 (1, 3)–(5, 7)，正好铺满 4×4 个整像素。
        assert_eq!(alpha_at(1, 3), 255);
        assert_eq!(alpha_at(4, 6), 255);
        assert_eq!(alpha_at(0, 3), 0, "左边不占半像素");
        assert_eq!(alpha_at(5, 3), 0, "右边不占半像素");
        assert_eq!(alpha_at(1, 2), 0, "上边不占半像素");
        assert_eq!(alpha_at(1, 7), 0, "下边不占半像素");
    }

    #[test]
    fn neighbouring_rects_share_one_snapped_edge() {
        let mut canvas = Canvas::new(10, 4).unwrap();
        canvas.fill_rect(0.4, 0.0, 4.0, 4.0, Color::rgb(255, 0, 0));
        canvas.fill_rect(4.4, 0.0, 4.0, 4.0, Color::rgb(0, 0, 255));
        let pixmap = canvas.into_pixmap();
        let left = pixmap.pixel(3, 1).unwrap();
        assert_eq!((left.red(), left.blue()), (255, 0));
        let right = pixmap.pixel(4, 1).unwrap();
        assert_eq!(
            (right.red(), right.blue()),
            (0, 255),
            "交界处不留缝也不混色"
        );
    }

    #[test]
    fn one_point_border_covers_exactly_one_pixel_strip() {
        let mut canvas = Canvas::new(10, 10).unwrap();
        canvas.fill_rect(0.0, 0.0, 10.0, 10.0, Color::rgb(255, 255, 255));
        let rect = Rect::from_xywh(1.2, 1.2, 7.1, 7.1).unwrap();
        canvas.stroke_round_rect(rect, 0.0, 1.0, Color::rgb(0, 0, 0));
        let pixmap = canvas.into_pixmap();
        let red_at = |x: u32, y: u32| pixmap.pixel(x, y).unwrap().red();
        assert_eq!(red_at(1, 5), 0, "左边框占第 1 列");
        assert_eq!(red_at(7, 5), 0, "右边框占第 7 列（贴着外框内侧）");
        assert_eq!(red_at(2, 5), 255, "边框内侧不该再糊一层");
        assert_eq!(red_at(0, 5), 255, "边框外侧不留半像素");
    }

    #[test]
    fn hsv_wheel_is_transparent_outside_and_colored_inside() {
        let pixmap = hsv_wheel_pixmap(32).expect("色盘");
        assert_eq!(pixmap.pixel(0, 0).unwrap().alpha(), 0);
        assert!(pixmap.pixel(16, 16).unwrap().alpha() > 200);
    }

    #[test]
    fn checkerboard_keeps_transparent_corners_and_gray_inside() {
        let pixmap = checkerboard_pixmap(20, 20, 8.0, 4).expect("透明栅格");
        assert_eq!(pixmap.pixel(0, 0).unwrap().alpha(), 0);
        assert_eq!(pixmap.pixel(10, 10).unwrap().alpha(), 255);
    }

    #[test]
    fn rounded_rect_pixmap_keeps_transparent_corners() {
        let pixmap = rounded_rect_pixmap(20, 20, 8.0, Color::rgba(0, 0, 0, 128)).unwrap();
        assert_eq!(pixmap.pixel(0, 0).unwrap().alpha(), 0);
        assert_eq!(pixmap.pixel(10, 10).unwrap().alpha(), 128);
        let edge = pixmap.pixel(2, 2).unwrap().alpha();
        assert!(edge > 0 && edge < 128, "圆角应有抗锯齿过渡：{edge}");
    }

    #[test]
    fn clip_rect_hides_everything_outside() {
        let mut canvas = Canvas::new(10, 10).unwrap();
        canvas.fill_rect(0.0, 0.0, 10.0, 10.0, Color::rgb(255, 0, 0));
        canvas.set_clip(2.0, 2.0, 3.0, 3.0);
        canvas.fill_rect(0.0, 0.0, 10.0, 10.0, Color::rgb(0, 0, 255));
        let coverage = [255_u8; 100];
        canvas.blend_mask(0, 0, 10, 10, &coverage, Color::rgb(0, 255, 0));
        let pixmap = canvas.into_pixmap();
        let inside = pixmap.pixel(2, 2).unwrap();
        assert_eq!(
            (inside.red(), inside.green(), inside.blue()),
            (0, 255, 0),
            "裁剪区内应画上"
        );
        let outside = pixmap.pixel(1, 1).unwrap();
        assert_eq!(
            (outside.red(), outside.green(), outside.blue()),
            (255, 0, 0),
            "裁剪区外保持原样"
        );
        let edge = pixmap.pixel(5, 5).unwrap();
        assert_eq!(
            (edge.red(), edge.green(), edge.blue()),
            (255, 0, 0),
            "裁剪区右 / 下边界外保持原样"
        );
    }
}
