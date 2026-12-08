//! 文本测量与整形适配：`View` / 编辑框只依赖这个 trait，不直接依赖渲染器。

use cloud_ui_render::FontSlot;
use cloud_ui_text::{LayoutStyle, ShapedText, grapheme_shape};

use crate::painter::Painter;

/// 一段文字的测量与整形入口。
///
/// `measure` 用于普通控件；`shape` 给编辑框，返回字形簇（含连字 / 上下文替换）。
pub trait TextShaper {
    fn measure(
        &mut self,
        text: &str,
        slot: FontSlot,
        size: f32,
        family: Option<&str>,
        ligatures: bool,
    ) -> (f32, f32);

    #[allow(clippy::too_many_arguments)]
    fn shape(
        &mut self,
        text: &str,
        slot: FontSlot,
        size: f32,
        family: Option<&str>,
        ligatures: bool,
        style: &LayoutStyle,
    ) -> ShapedText;

    /// 这个 shaper 是否真的会按字形簇整形；`MeasureShaper` 返回 `false`，
    /// 编辑框据此关闭连字渲染，避免“布局按 grapheme、绘制按连字”。
    fn supports_shaping(&self) -> bool {
        false
    }

    /// 带字重 / 斜体的整形；不支持时退回普通整形（只影响 `font_flag` 的编辑框）。
    #[allow(clippy::too_many_arguments)]
    fn shape_styled(
        &mut self,
        text: &str,
        slot: FontSlot,
        size: f32,
        family: Option<&str>,
        ligatures: bool,
        _weight: u16,
        _italic: bool,
        style: &LayoutStyle,
    ) -> ShapedText {
        self.shape(text, slot, size, family, ligatures, style)
    }
}

/// 只有测量能力时的兼容实现：逐 grapheme 生成字形簇，不产生连字。
pub struct MeasureShaper<F> {
    measure: F,
}

impl<F> MeasureShaper<F> {
    pub fn new(measure: F) -> Self {
        Self { measure }
    }
}

impl<F> TextShaper for MeasureShaper<F>
where
    F: FnMut(&str, FontSlot, f32) -> (f32, f32),
{
    fn measure(
        &mut self,
        text: &str,
        slot: FontSlot,
        size: f32,
        _family: Option<&str>,
        _ligatures: bool,
    ) -> (f32, f32) {
        (self.measure)(text, slot, size)
    }

    fn shape(
        &mut self,
        text: &str,
        slot: FontSlot,
        size: f32,
        _family: Option<&str>,
        _ligatures: bool,
        style: &LayoutStyle,
    ) -> ShapedText {
        let mut measure = |text: &str| (self.measure)(text, slot, size).0;
        grapheme_shape(text, style, &mut measure)
    }
}

/// 直接用 `Painter` 的测量 / 整形实现（对话框等没有 `Context` 的地方用）。
pub struct PainterShaper<'a> {
    pub painter: &'a mut Painter,
}

impl TextShaper for PainterShaper<'_> {
    fn measure(
        &mut self,
        text: &str,
        slot: FontSlot,
        size: f32,
        family: Option<&str>,
        ligatures: bool,
    ) -> (f32, f32) {
        self.painter
            .measure_text_family(text, slot, size, family, ligatures)
    }

    fn shape(
        &mut self,
        text: &str,
        slot: FontSlot,
        size: f32,
        family: Option<&str>,
        ligatures: bool,
        style: &LayoutStyle,
    ) -> ShapedText {
        self.painter
            .shape_text(text, slot, size, family, ligatures, style)
    }

    fn shape_styled(
        &mut self,
        text: &str,
        slot: FontSlot,
        size: f32,
        family: Option<&str>,
        ligatures: bool,
        weight: u16,
        italic: bool,
        style: &LayoutStyle,
    ) -> ShapedText {
        self.painter
            .shape_text_styled(text, slot, size, family, ligatures, weight, italic, style)
    }

    fn supports_shaping(&self) -> bool {
        true
    }
}
