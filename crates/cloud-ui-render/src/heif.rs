//! HEIF / HEIC 解码：纯 Rust [`heic_decoder`] + [`qcms`] 色彩管理。
//!
//! `decode_image` 先按 `ftyp` 品牌识别 HEIF，再交给这里；容器里的旋转 / 镜像 /
//! 裁剪由解码器默认应用，RGB 之后用文件里的 ICC 配置转换到 sRGB，最后转成
//! tiny-skia 的预乘 RGBA 位图。
//!
//! **HEVC 专利提示**：这里只支持 HEVC 编码的 HEIF（HEIC）。`heic-decoder` 的
//! MIT / Apache-2.0 只覆盖代码版权，不授予 HEVC 专利许可；分发或商用包含 HEVC
//! 解码功能的二进制前，请自行评估 MPEG LA / HEVC Advance / Via LA 等专利池的许可。

use tiny_skia::Pixmap;

use crate::error::RenderError;
use crate::image::rgba_to_pixmap_with_limit;

/// HEIF 的像素上限：48 Mi 像素，覆盖 8064×6048（48MP iPhone）。
///
/// 比普通图片的 16M 宽松；48MP RGBA 位图约 190 MB，解码峰值内存会更高。
const MAX_HEIF_PIXELS: u64 = 48 * 1024 * 1024;

/// HEIF `ftyp` 的 major brand；覆盖 HEVC 静帧（`heic` / `heix`）与通用
/// HEIF（`mif1` / `msf1`）。AVIF 也是 `mif1`，交给解码器报“不支持”而不是误判成 JPEG。
const HEIF_BRANDS: &[[u8; 4]] = &[
    *b"heic", *b"heix", *b"hevc", *b"hevx", *b"heim", *b"heis", *b"hevm", *b"hevs", *b"mif1",
    *b"msf1", *b"mif2",
];

/// 是否是 HEIF 容器。
pub(crate) fn is_heif(bytes: &[u8]) -> bool {
    if bytes.len() < 12 || &bytes[4..8] != b"ftyp" {
        return false;
    }
    let Ok(brand) = <[u8; 4]>::try_from(&bytes[8..12]) else {
        return false;
    };
    HEIF_BRANDS.contains(&brand)
}

/// 解码 HEIF / HEIC 字节。
pub(crate) fn decode(bytes: &[u8]) -> Result<Pixmap, RenderError> {
    let info = heic_decoder::probe(bytes).map_err(|error| RenderError::InvalidImage {
        message: format!("HEIF 探测失败：{error}"),
    })?;
    let (Ok(width), Ok(height)) = (u32::try_from(info.width), u32::try_from(info.height)) else {
        return Err(RenderError::InvalidImage {
            message: "HEIF 尺寸超出支持范围".to_owned(),
        });
    };
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_HEIF_PIXELS {
        return Err(RenderError::InvalidSize { width, height });
    }

    let decoded = heic_decoder::decode(bytes).map_err(|error| RenderError::InvalidImage {
        message: format!("HEIF 解码失败：{error}"),
    })?;
    let icc = decoded.metadata.icc_profile.clone();
    let rgba = decoded
        .to_rgba8()
        .map_err(|error| RenderError::InvalidImage {
            message: format!("HEIF 转 RGBA 失败：{error}"),
        })?;
    drop(decoded);
    if rgba.width != width as usize || rgba.height != height as usize {
        return Err(RenderError::InvalidImage {
            message: format!(
                "HEIF 尺寸不一致：probe {width}×{height}，解码 {}×{}",
                rgba.width, rgba.height
            ),
        });
    }

    let premultiplied = rgba.premultiplied;
    let mut data = rgba.data;
    if let Some(icc) = icc.as_deref() {
        apply_icc_profile(&mut data, icc, premultiplied);
    }
    rgba_to_pixmap_with_limit(width, height, &data, premultiplied, MAX_HEIF_PIXELS)
}

/// 解析 ICC 配置并转换到 sRGB；失败时保持原数据，返回是否实际转换。
///
/// 预乘 alpha 的数据先还原成直通颜色再做色彩转换，转换后重新预乘。
fn apply_icc_profile(rgba: &mut [u8], icc: &[u8], premultiplied: bool) -> bool {
    if icc.is_empty() {
        return false;
    }
    let Some(source) = qcms::Profile::new_from_slice(icc, false) else {
        tracing::warn!("HEIF 的 ICC 配置无法解析，按未管理颜色显示");
        return false;
    };
    if source.is_sRGB() {
        return false;
    }
    if premultiplied {
        unpremultiply_rgba(rgba);
    }
    let applied = transform_to_srgb(rgba, &source);
    if premultiplied {
        premultiply_rgba(rgba);
    }
    applied
}

/// 预乘 RGBA → 直通 RGBA；alpha 为 0 时颜色归零。
fn unpremultiply_rgba(rgba: &mut [u8]) {
    for pixel in rgba.as_chunks_mut::<4>().0 {
        let alpha = pixel[3];
        if alpha == 0 {
            pixel[..3].fill(0);
            continue;
        }
        for channel in &mut pixel[..3] {
            let value = (u32::from(*channel) * 255 + u32::from(alpha) / 2) / u32::from(alpha);
            *channel = value.min(255) as u8;
        }
    }
}

/// 直通 RGBA → 预乘 RGBA（四舍五入）。
fn premultiply_rgba(rgba: &mut [u8]) {
    for pixel in rgba.as_chunks_mut::<4>().0 {
        let alpha = u32::from(pixel[3]);
        for channel in &mut pixel[..3] {
            *channel = ((u32::from(*channel) * alpha + 127) / 255) as u8;
        }
    }
}

/// 把 RGBA8 从 `source` 转到 sRGB；源已经是 sRGB 时跳过。
fn transform_to_srgb(rgba: &mut [u8], source: &qcms::Profile) -> bool {
    if source.is_sRGB() {
        return false;
    }
    let mut target = qcms::Profile::new_sRGB();
    target.precache_output_transform();
    let Some(transform) = qcms::Transform::new(
        source,
        &target,
        qcms::DataType::RGBA8,
        qcms::Intent::Perceptual,
    ) else {
        tracing::warn!("HEIF 的 ICC 配置不支持 RGBA8 到 sRGB 的转换，按未管理颜色显示");
        return false;
    };
    transform.apply(rgba);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ftyp(brand: &[u8; 4]) -> Vec<u8> {
        let mut bytes = vec![0, 0, 0, 20];
        bytes.extend_from_slice(b"ftyp");
        bytes.extend_from_slice(brand);
        bytes.extend_from_slice(&[0, 0, 0, 0]);
        bytes
    }

    /// 与 sRGB 同色域、但 gamma 2.2 的 profile；用来触发一次真实转换。
    fn gamma_srgb_profile() -> Box<qcms::Profile> {
        let white_point = qcms::CIE_xyY {
            x: 0.3127,
            y: 0.3290,
            Y: 1.0,
        };
        let primaries = qcms::CIE_xyYTRIPLE {
            red: qcms::CIE_xyY {
                x: 0.640,
                y: 0.330,
                Y: 1.0,
            },
            green: qcms::CIE_xyY {
                x: 0.300,
                y: 0.600,
                Y: 1.0,
            },
            blue: qcms::CIE_xyY {
                x: 0.150,
                y: 0.060,
                Y: 1.0,
            },
        };
        qcms::Profile::new_rgb_with_gamma_set(white_point, primaries, 2.2, 2.2, 2.2)
            .expect("gamma 2.2 profile")
    }

    #[test]
    fn detects_heif_brands() {
        assert!(is_heif(&ftyp(b"heic")));
        assert!(is_heif(&ftyp(b"heix")));
        assert!(is_heif(&ftyp(b"mif1")));
        assert!(!is_heif(b"\x89PNG\r\n\x1a\n"));
        assert!(!is_heif(b"not an image"));
    }

    #[test]
    fn heif_limit_covers_48mp() {
        const { assert!(MAX_HEIF_PIXELS >= 8064 * 6048) };
    }

    #[test]
    fn invalid_icc_is_ignored() {
        let mut data = [1, 2, 3, 4];
        assert!(!apply_icc_profile(&mut data, b"not an icc", false));
        assert_eq!(data, [1, 2, 3, 4]);
    }

    #[test]
    fn premultiplied_alpha_round_trips() {
        let mut data = [100, 50, 25, 128];
        let original = data;
        unpremultiply_rgba(&mut data);
        premultiply_rgba(&mut data);
        for (after, before) in data.iter().zip(original) {
            assert!(
                i16::from(*after).abs_diff(i16::from(before)) <= 1,
                "{data:?} 与 {original:?} 相差超过 1"
            );
        }
    }

    #[test]
    fn color_transform_preserves_alpha() {
        let source = gamma_srgb_profile();
        assert!(!source.is_sRGB());
        let mut data = [10, 200, 30, 128];
        assert!(transform_to_srgb(&mut data, &source));
        assert_eq!(data[3], 128, "alpha 必须保留");
    }
}
