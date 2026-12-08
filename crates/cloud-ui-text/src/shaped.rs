//! 整形后的文本片段：字形簇与原始字节范围的映射。
//!
//! `Editor` / `TextLayout` 只依赖这里的纯数据类型，不依赖具体字体或渲染器。
//! 平台 / 渲染层负责把字体整形结果填成这些结构。

/// 一个字形簇：对应原始文本的 `[start, end)` 字节范围。
///
/// 一个簇可以覆盖多个 grapheme（例如 `->`、`fi`、`ffi`），
/// 因此光标 / 选区不能只按 grapheme 计算。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShapedGlyph {
    /// 原始文本中的字节起点。
    pub start: usize,
    /// 原始文本中的字节终点（不含）。
    pub end: usize,
    /// 行内 x（点）。
    pub x: f32,
    /// 推进宽度（点）。
    pub width: f32,
    /// 是否从右往左（RTL）。
    pub rtl: bool,
}

/// 整形后的一行。
#[derive(Debug, Clone, PartialEq)]
pub struct ShapedLine {
    /// 原始文本中的字节起点。
    pub start: usize,
    /// 原始文本中的字节终点（不含）。
    pub end: usize,
    /// 行顶边（点）。
    pub y: f32,
    /// 行宽（点）。
    pub width: f32,
    /// 段落方向是否为 RTL。
    pub rtl: bool,
    /// 字形簇，按视觉顺序排列。
    pub glyphs: Vec<ShapedGlyph>,
}

/// 一段文本的整形结果。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ShapedText {
    pub lines: Vec<ShapedLine>,
}
