//! 进程内候选窗的画法：GDI 字体、布局与落笔。
//!
//! DLL 会被加载进每个应用进程，链整套渲染库不划算；TSF 进程里也读不到用户主题目录。
//! 所以这里只用系统字族 + Server 下发的字号 / 字重 / 主题色，用 GDI 画一张位图交给分层窗口。
//! 外观与 Server 候选窗不必逐像素一致，选词、高亮、分页这些行为一致即可。

use windows::Win32::Foundation::{COLORREF, RECT};
use windows::Win32::Graphics::Gdi::{
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, CreateSolidBrush, DEFAULT_CHARSET,
    DeleteObject, FF_DONTCARE, FillRect, GGI_MARK_NONEXISTING_GLYPHS, GdiFlush, GetGlyphIndicesW,
    GetTextExtentPoint32W, GetTextMetricsW, HBRUSH, HDC, HFONT, OUT_TT_PRECIS, SelectObject,
    SetBkMode, SetTextColor, TEXTMETRICW, TRANSPARENT, TextOutW, VARIABLE_PITCH,
};
use windows::core::PCWSTR;

use cloudime_core::Candidate;
use cloudime_platform::LayoutMode;
use cloudime_platform::protocol::{CandidateStyle, Frame, OnlineState, PreeditKind};

use super::canvas::Canvas;

/// 系统界面字族：DLL 进程里不一定装得到用户配置的字体，统一用它（缺字时 GDI 会回退）。
/// 字族为空时的系统界面字体；Server 下发的字体族没装时 GDI 也会自动回退。
const DEFAULT_FACE: &str = "Microsoft YaHei UI";

/// 常规字重；windows crate 未导出。
const FW_NORMAL: i32 = 400;

/// 普通序号与候选文本之间的间隙（逻辑像素）。
const INDEX_GAP: i32 = 4;

/// 注解（词性）与屏幕提示的颜色：与 cloud-ui 的 `gloss` 一致（50% 黑）。
const GLOSS: u32 = 0x7F00_0000;

/// 右侧键位映射面板：格子边长相对候选字号的倍数，及上下限（物理像素）。
const KEY_MAP_CELL_RATIO: f32 = 2.8;
const KEY_MAP_MIN_CELL: i32 = 32;
const KEY_MAP_MAX_CELL: i32 = 88;
/// 面板里的字号 / 内边距比例（与 cloud-ui 的键位映射参考一致）。
const KEY_MAP_KEY_FONT_RATIO: f32 = 7.0 / 46.0;
const KEY_MAP_MAPPING_FONT_RATIO: f32 = 11.0 / 46.0;
const KEY_MAP_INSET_RATIO: f32 = 3.0 / 46.0;

/// 附加文字行（按键提示 / 在线翻译 / 屏幕提示）能让窗口加宽到的最多逻辑像素；再长就截断加 `…`。
const EXTRA_MAX_WIDTH: f32 = 420.0;

/// 说明面板（u 模式提示 / V 模式 / 高级计算）：正文折行宽度上限与面板最小宽度（逻辑像素）。
const HELP_MAX_TEXT_WIDTH: f32 = 520.0;
const HELP_MIN_WIDTH: f32 = 360.0;

/// 右侧面板存在时，高亮条与窗口左边缘 / 分隔线之间留的**物理像素**（两边一样宽）。
const SIDE_INSET: i32 = 4;

/// `0xAARRGGBB` 的 R / G / B 拆出来，按 COLORREF 的低位到高位重排（低位是 R）。
pub(crate) fn rgb(argb: u32) -> COLORREF {
    let r = (argb >> 16) & 0xFF;
    let g = (argb >> 8) & 0xFF;
    let b = argb & 0xFF;
    COLORREF(r | (g << 8) | (b << 16))
}

/// 一段要画在画布上的内容。
#[derive(Clone)]
struct Text {
    text: Vec<u16>,
    rect: RECT,
}

/// 拼音行里一段的画法。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PreeditStyle {
    /// 已经敲上、参与本次候选的拼音。
    Typed,
    /// 还没敲 / 不参与的剩余音节，用角标色。
    Rest,
    /// 拼写纠错里被改掉的原字母，加删除线。
    Struck,
}

/// 拼音行里的一段。
#[derive(Clone)]
struct PreeditPiece {
    text: Vec<u16>,
    rect: RECT,
    style: PreeditStyle,
}

/// 顶部拼音行：各段与光标。
#[derive(Clone)]
struct PreeditLine {
    pieces: Vec<PreeditPiece>,
    /// 光标在行里的位置（`frame.cursor` 那一位前面）。
    caret: Option<RECT>,
}

/// 翻译 Tip 一段的颜色来源。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TipTone {
    /// 词性 / 分隔符 / 读音括号。
    Meta,
    /// 释义：这个词条还没学会。
    Fresh,
    /// 释义：这个词条学会了。
    Learned,
    /// 以词定字模式的底部标签：用候选项文本色。
    Text,
}

/// 翻译 Tip 的一段（词性斜体、释义常规，颜色按 [`TipTone`]）。
#[derive(Clone)]
struct TipPiece {
    text: Vec<u16>,
    rect: RECT,
    tone: TipTone,
    italic: bool,
}

/// 候选格里的内联片段：`translate` 用翻译字体，`fresh` 用翻译 Tip 未学习色。
#[derive(Clone)]
struct InlineText {
    text: Vec<u16>,
    translate: bool,
    fresh: bool,
}

/// 一个候选格：页内下标、外框、序号 / 候选 / 辅助码三段。
#[derive(Clone)]
struct Cell {
    index: usize,
    rect: RECT,
    label: Vec<u16>,
    text: Vec<u16>,
    /// 音节纠错的字内标注；`None` 时 `text` 一个样式画。
    inline: Option<Vec<InlineText>>,
    auxiliary: Option<AuxiliaryText>,
    badge: Option<String>,
    /// 多释义选择屏里的词性注解，如 `(动)`。
    annotation: Option<Vec<u16>>,
}

/// 候选词右边的那段辅助码：两头带 `[` `]`，已经敲上的那几位画下划线。
#[derive(Clone)]
struct AuxiliaryText {
    /// `[` + 已敲 + 未敲 + `]` 一整段。
    text: Vec<u16>,
    /// 已敲那几位的宽度（物理像素）。
    typed_width: i32,
}

/// 「额外内容」区的一行：正文 + 可选角标（云输入候选的「云」/「☁️」）。
#[derive(Clone)]
struct HintLine {
    text: Text,
    badge: Option<Text>,
}

/// 底部那一行在线翻译：第一行有小字前缀（在线 / 在线翻译失败：），正文可以有多行。
#[derive(Clone)]
struct OnlineText {
    prefix: Option<Text>,
    /// 每行正文（第一行已经让出前缀的宽度）。
    lines: Vec<Text>,
    /// 拿到译文了（正文用额外内容色），否则用 Tip 的浅色。
    done: bool,
}

/// 右侧键位映射面板（u 模式符号窗口把辅助窗口合进来画）。
#[derive(Clone)]
struct SymbolPanel {
    /// 左侧候选列与面板之间的竖直分隔线。
    separator: RECT,
    cells: Vec<SymbolCell>,
    /// 最后一排左边空白处的分类提示（最多 3 行）。
    footer: Vec<Text>,
}

/// 键位映射里的一格。
#[derive(Clone)]
struct SymbolCell {
    rect: RECT,
    key: Vec<u16>,
    shifted: Vec<u16>,
    mapping: Vec<u16>,
}

/// 右侧说明面板（u 模式提示 / V 模式 / 高级计算）：标题 + 正文各行 + 退出提示。
#[derive(Clone)]
struct HelpPanel {
    /// 与左侧候选列之间的竖直分隔线。
    separator: RECT,
    title: Text,
    body: Vec<Text>,
    footer: Vec<Text>,
}

/// 一帧算好的布局（画布坐标）。
#[derive(Clone)]
pub(crate) struct Layout {
    pub width: i32,
    pub height: i32,
    /// 左侧候选列自己的宽度（不含右侧键位映射面板）：高亮条铺满整行时按它算。
    content_width: i32,
    preedit: Option<PreeditLine>,
    cells: Vec<Cell>,
    page: Option<Text>,
    /// 翻译 Tip：按段画（词性斜体、释义分色），放不下时逐段截断加 `…`。
    tip: Vec<TipPiece>,
    /// 屏幕提示（脚本消息 / 升级提示），拼音行下面单独一行。
    notice: Option<Text>,
    /// 在线翻译（可多行）。
    online: Option<OnlineText>,
    /// 通用额外内容提示，逐行画（每行可带角标）。
    hints: Vec<HintLine>,
    /// u 模式符号窗口的右侧键位映射面板。
    symbol_aux: Option<SymbolPanel>,
    /// 说明面板（u 模式提示 / V 模式 / 高级计算）。
    v_help: Option<HelpPanel>,
}

impl Layout {
    /// 这一帧有几个候选格（动画判断布局有没有变）。
    pub(crate) fn cell_count(&self) -> usize {
        self.cells.len()
    }

    /// 右侧面板（u 模式键位映射 / 说明面板）的分隔线横坐标；没有面板就是 `None`。
    fn side_separator_left(&self) -> Option<i32> {
        self.symbol_aux
            .as_ref()
            .map(|panel| panel.separator.left)
            .or_else(|| self.v_help.as_ref().map(|panel| panel.separator.left))
    }
}

/// 一帧渲染要用的 GDI 资源（字体是系统资源，用 `Drop` 释放）。
pub(crate) struct Resources {
    dpi: u32,
    style: CandidateStyle,
    candidate_font: HFONT,
    index_font: HFONT,
    tip_font: HFONT,
    /// 翻译 Tip 的词性用斜体。
    tip_italic_font: HFONT,
    pinyin_font: HFONT,
    candidate_height: i32,
    index_height: i32,
    tip_height: i32,
    pinyin_height: i32,
    /// 拼音行光标宽度（物理像素）。
    caret_width: i32,
    padding: i32,
    row_gap: i32,
    radius: i32,
    cell_padding: i32,
    /// 展开成网格时每格的最大宽度（物理像素，`0` = 不限）。
    max_cell_width: i32,
    /// 右侧键位映射面板：格子边长 / 字体与字高。
    key_map_cell: i32,
    key_map_font: HFONT,
    key_map_label_font: HFONT,
    key_map_footer_font: HFONT,
    key_map_font_height: i32,
    key_map_label_height: i32,
    key_map_footer_height: i32,
    /// 附加文字行能让窗口加宽的上限（物理像素）。
    extra_max_width: i32,
    /// V 模式介绍面板正文的折行宽度上限与面板最小宽度（物理像素）。
    help_text_width: i32,
    help_min_width: i32,
}

impl Resources {
    /// 按 DPI 与 Server 下发的样式建字体；字号是点（pt），要换成像素。
    pub(crate) fn new(style: &CandidateStyle, dpi: u32) -> Self {
        let dpi = dpi.max(96);
        let candidate_px = points_to_px(style.candidate_size, dpi).max(10);
        let pinyin_px = points_to_px(style.pinyin_size, dpi).max(8);
        let index_px = points_to_px(style.index_size, dpi).max(8);
        let tip_px = points_to_px(style.tip_size, dpi).max(8);
        let weight = i32::from(style.weight.clamp(100, 900));
        let scale = dpi as f32 / 96.0;
        let padding = (style.padding * scale).round() as i32;
        let row_gap = (style.row_gap * scale).round() as i32;
        let radius = (style.radius * scale).round() as i32;
        let cell_padding = (4.0 * scale).round() as i32;
        let max_cell_width = if style.max_cell_width > 0.0 {
            (style.max_cell_width * scale).round() as i32
        } else {
            0
        };
        let candidate_font = make_font(candidate_px, weight, &style.candidate_family, false);
        let index_font = make_font(index_px, FW_NORMAL, &style.index_family, false);
        let tip_font = make_font(tip_px, FW_NORMAL, &style.tip_family, false);
        let tip_italic_font = make_font(tip_px, FW_NORMAL, &style.tip_family, true);
        let pinyin_font = make_font(pinyin_px, FW_NORMAL, &style.pinyin_family, false);
        let key_map_cell = ((candidate_px as f32 * KEY_MAP_CELL_RATIO).round() as i32)
            .clamp(KEY_MAP_MIN_CELL, KEY_MAP_MAX_CELL);
        let key_map_font = make_font(
            (((key_map_cell as f32 * KEY_MAP_MAPPING_FONT_RATIO).round() as i32)
                + points_to_px(3.0, dpi))
            .max(8),
            FW_NORMAL,
            &style.pinyin_family,
            false,
        );
        let key_map_label_font = make_font(
            (((key_map_cell as f32 * KEY_MAP_KEY_FONT_RATIO).round() as i32)
                + points_to_px(1.0, dpi))
            .max(8),
            FW_NORMAL,
            &style.index_family,
            false,
        );
        let key_map_footer_font = make_font(
            ((((key_map_cell as f32 * KEY_MAP_KEY_FONT_RATIO).round() as i32)
                + points_to_px(1.0, dpi))
            .max(8)
                + points_to_px(4.0, dpi))
            .max(8),
            FW_NORMAL,
            &style.index_family,
            false,
        );
        let mut resources = Self {
            dpi,
            style: style.clone(),
            candidate_font,
            index_font,
            tip_font,
            tip_italic_font,
            pinyin_font,
            candidate_height: candidate_px,
            index_height: index_px,
            tip_height: tip_px,
            pinyin_height: pinyin_px,
            caret_width: ((1.5 * scale).round() as i32).max(1),
            padding: padding.max(2),
            row_gap: row_gap.max(0),
            radius: radius.max(0),
            cell_padding: cell_padding.max(2),
            max_cell_width: max_cell_width.max(0),
            key_map_cell,
            key_map_font,
            key_map_label_font,
            key_map_footer_font,
            key_map_font_height: candidate_px,
            key_map_label_height: index_px,
            key_map_footer_height: index_px,
            extra_max_width: (EXTRA_MAX_WIDTH * scale).round() as i32,
            help_text_width: (HELP_MAX_TEXT_WIDTH * scale).round() as i32,
            help_min_width: (HELP_MIN_WIDTH * scale).round() as i32,
        };
        resources.candidate_height = resources.measure_height(resources.candidate_font);
        resources.index_height = resources.measure_height(resources.index_font);
        resources.tip_height = resources.measure_height(resources.tip_font);
        resources.pinyin_height = resources.measure_height(resources.pinyin_font);
        resources.key_map_font_height = resources.measure_height(resources.key_map_font);
        resources.key_map_label_height = resources.measure_height(resources.key_map_label_font);
        resources.key_map_footer_height = resources.measure_height(resources.key_map_footer_font);
        resources
    }

    /// 这些资源还合不合用（DPI / 样式变了就重建）。
    pub(crate) fn matches(&self, style: &CandidateStyle, dpi: u32) -> bool {
        self.dpi == dpi.max(96) && self.style == *style
    }

    pub(crate) fn radius(&self) -> i32 {
        self.radius
    }

    fn measure_height(&self, font: HFONT) -> i32 {
        let screen = unsafe { windows::Win32::Graphics::Gdi::GetDC(None) };
        if screen.is_invalid() {
            return 16;
        }
        let previous = unsafe { SelectObject(screen, font.into()) };
        let mut metrics = TEXTMETRICW::default();
        let ok = unsafe { GetTextMetricsW(screen, &mut metrics) }.as_bool();
        unsafe {
            let _ = SelectObject(screen, previous);
            let _ = windows::Win32::Graphics::Gdi::ReleaseDC(None, screen);
        }
        if ok { metrics.tmHeight.max(1) } else { 16 }
    }

    fn with_font<R>(&self, hdc: HDC, font: HFONT, f: impl FnOnce() -> R) -> R {
        let previous = unsafe { SelectObject(hdc, font.into()) };
        let result = f();
        unsafe {
            let _ = SelectObject(hdc, previous);
        }
        result
    }

    fn text_width(&self, hdc: HDC, font: HFONT, text: &[u16]) -> i32 {
        self.with_font(hdc, font, || {
            let mut size = windows::Win32::Foundation::SIZE::default();
            let ok = unsafe { GetTextExtentPoint32W(hdc, text, &mut size) }.as_bool();
            if ok { size.cx } else { 0 }
        })
    }

    fn index_width(&self, hdc: HDC, text: &[u16]) -> i32 {
        self.text_width(hdc, self.index_font, text)
    }

    /// 候选词内联分段的宽度：纠正的字用候选字体，读音用翻译字体。
    fn inline_width(&self, hdc: HDC, inline: &[InlineText]) -> i32 {
        inline
            .iter()
            .map(|span| {
                let font = if span.translate {
                    self.tip_font
                } else {
                    self.candidate_font
                };
                self.text_width(hdc, font, &span.text)
            })
            .sum()
    }

    fn cell_text_width(&self, hdc: HDC, cell: &Cell) -> i32 {
        match &cell.inline {
            Some(inline) => self.inline_width(hdc, inline),
            None => self.text_width(hdc, self.candidate_font, &cell.text),
        }
    }

    /// 把文本裁到 `max_width` 内，末尾加 `…`；用于提示行（Tip / 屏幕提示）。
    fn fit_text(&self, hdc: HDC, text: &str, max_width: i32) -> String {
        self.truncate_to(hdc, self.tip_font, text, max_width).0
    }

    /// 按指定字体把文本裁到 `max_width` 内，末尾加 `…`（展开网格里每格的最大宽度用）。
    fn fit_font_text(&self, hdc: HDC, font: HFONT, text: &str, max_width: i32) -> Vec<u16> {
        utf16(&self.truncate_to(hdc, font, text, max_width).0)
    }

    /// 把文本裁到 `budget` 内，返回（文本，宽度）；放不下时末尾加 `…`，连 `…` 都放不下就给空串。
    fn truncate_to(&self, hdc: HDC, font: HFONT, text: &str, budget: i32) -> (String, i32) {
        if budget <= 0 {
            return (String::new(), 0);
        }
        let width = self.text_width(hdc, font, &utf16(text));
        if width <= budget {
            return (text.to_owned(), width);
        }
        let ellipsis_width = self.text_width(hdc, font, &utf16("…"));
        if ellipsis_width > budget {
            return (String::new(), 0);
        }
        let mut fitted = String::new();
        for ch in text.chars() {
            let mut candidate = fitted.clone();
            candidate.push(ch);
            if self.text_width(hdc, font, &utf16(&candidate)) + ellipsis_width > budget {
                break;
            }
            fitted.push(ch);
        }
        fitted.push('…');
        let width = self.text_width(hdc, font, &utf16(&fitted));
        (fitted, width)
    }

    /// 按指定字体把文本贪心折行到 `max_width` 内（逐字符，适合中日文）；显式 `\n` 强制换行。
    fn wrap_font_text(&self, hdc: HDC, font: HFONT, text: &str, max_width: i32) -> Vec<String> {
        if max_width <= 0 {
            return Vec::new();
        }
        let mut lines = Vec::new();
        for paragraph in text.split('\n') {
            let mut current = String::new();
            for ch in paragraph.chars() {
                let mut candidate = current.clone();
                candidate.push(ch);
                if !current.is_empty() && self.text_width(hdc, font, &utf16(&candidate)) > max_width
                {
                    lines.push(current);
                    current = ch.to_string();
                } else {
                    current = candidate;
                }
            }
            if !current.is_empty() {
                lines.push(current);
            }
        }
        lines
    }

    /// 文本里的字符这个字体都画得出来吗（GDI 缺字时 `GetGlyphIndicesW` 返回 0xFFFF）。
    fn font_covers(&self, hdc: HDC, font: HFONT, text: &[u16]) -> bool {
        if text.iter().all(|&ch| ch <= 0x20) {
            return true;
        }
        self.with_font(hdc, font, || {
            let mut glyphs = vec![0u16; text.len()];
            let count = unsafe {
                GetGlyphIndicesW(
                    hdc,
                    PCWSTR(text.as_ptr()),
                    text.len() as i32,
                    glyphs.as_mut_ptr(),
                    GGI_MARK_NONEXISTING_GLYPHS,
                )
            };
            count != u32::MAX && !glyphs.contains(&0xFFFF)
        })
    }

    /// 键位映射里的文字用哪套字体：假名按 `fallback_first` 直接用补充字体；
    /// 其余先用拼音字体，缺字才换补充字体（与常规窗口的辅助窗口一致）。
    fn pick_key_map_font(
        &self,
        hdc: HDC,
        text: &[u16],
        fallback: Option<HFONT>,
        fallback_first: bool,
    ) -> HFONT {
        let Some(fallback) = fallback else {
            return self.key_map_font;
        };
        if fallback_first {
            return fallback;
        }
        if self.font_covers(hdc, self.key_map_font, text) {
            self.key_map_font
        } else if self.font_covers(hdc, fallback, text) {
            fallback
        } else {
            self.key_map_font
        }
    }

    /// 把翻译 Tip 的各段按预算排开（放不下就逐段截断，截断的那段后面不再画），返回（各段，总宽）。
    fn tip_pieces(
        &self,
        hdc: HDC,
        specs: &[(String, TipTone, bool)],
        left: i32,
        top: i32,
        budget: i32,
    ) -> (Vec<TipPiece>, i32) {
        let mut pieces = Vec::new();
        let mut x = left;
        let mut remaining = budget;
        for (text, tone, italic) in specs {
            if remaining <= 0 {
                break;
            }
            // 词性用斜体，与常规候选窗口一致。
            let font = if *italic {
                self.tip_italic_font
            } else {
                self.tip_font
            };
            let (shown, width) = self.truncate_to(hdc, font, text, remaining);
            if shown.is_empty() {
                break;
            }
            let truncated = shown != *text;
            pieces.push(TipPiece {
                text: utf16(&shown),
                rect: RECT {
                    left: x,
                    top,
                    right: x + width,
                    bottom: top + self.tip_height,
                },
                tone: *tone,
                italic: *italic,
            });
            x += width;
            remaining -= width;
            if truncated {
                break;
            }
        }
        (pieces, x - left)
    }

    /// 量出这一帧的布局；空帧给零尺寸。`reverse` 只在竖排摆到光标上方时为真。
    pub(crate) fn layout(&self, hdc: HDC, frame: &Frame, reverse: bool) -> Layout {
        let mut layout = Layout {
            width: 0,
            height: 0,
            preedit: None,
            cells: Vec::new(),
            page: None,
            tip: Vec::new(),
            notice: None,
            online: None,
            hints: Vec::new(),
            content_width: 0,
            symbol_aux: None,
            v_help: None,
        };
        let items = &frame.candidates.items;
        if frame.is_empty() {
            return layout;
        }
        // 多释义选择那一屏：顶部一行画词条、行换成释义，不画页码与 Tip。
        let choices = frame.tip_choices.as_ref();
        let vertical =
            frame.layout == LayoutMode::Vertical && frame.columns == 0 && choices.is_none();
        let compact = !vertical && frame.columns == 0 && self.style.compact && choices.is_none();

        // 顶部一行：常规是拼音串（`preedit` 配成「只在行内」时没有），多释义屏是被翻译的词条。
        let top_pieces: Vec<(String, PreeditStyle)> = match choices {
            Some(choices) => vec![(choices.word.clone(), PreeditStyle::Typed)],
            None if frame.preedit_mode.in_window() => frame
                .preedit
                .iter()
                .map(|segment| {
                    let style = match segment.kind {
                        PreeditKind::Typed => PreeditStyle::Typed,
                        PreeditKind::Rest => PreeditStyle::Rest,
                        PreeditKind::Corrected => PreeditStyle::Struck,
                    };
                    (segment.text.clone(), style)
                })
                .collect(),
            None => Vec::new(),
        };
        let show_top = !top_pieces.is_empty();
        let top_widths: Vec<i32> = top_pieces
            .iter()
            .map(|(text, _)| self.text_width(hdc, self.pinyin_font, &utf16(text)))
            .collect();
        let top_text_width: i32 = top_widths.iter().sum();
        // 拼音行末尾留出光标那一格：常规候选窗口总是画一根光标，算术上也要占宽。
        let top_width = if show_top {
            top_text_width + self.caret_width
        } else {
            0
        };
        let top_line_height = if show_top {
            self.pinyin_height + self.row_gap
        } else {
            0
        };

        // 网格（展开「更多候选项」）不画序号，和常规候选窗口一致。
        let hide_index = choices.is_none() && (frame.hide_index || frame.columns > 0);
        let row_count = match choices {
            Some(choices) => choices.senses.len(),
            None => items.len(),
        };
        let labels: Vec<Vec<u16>> = (0..row_count)
            .map(|index| {
                if hide_index {
                    Vec::new()
                } else {
                    utf16(&self.style.item_number_style.format(index + 1))
                }
            })
            .collect();
        let texts: Vec<Vec<u16>> = match choices {
            Some(choices) => choices
                .senses
                .iter()
                .map(|sense| utf16(&sense.text))
                .collect(),
            None => items
                .iter()
                .map(|candidate| utf16(candidate.display_and_hint().0))
                .collect(),
        };
        let inline_texts: Vec<Option<Vec<InlineText>>> = match choices {
            Some(_) => vec![None; row_count],
            None => items.iter().map(inline_text).collect(),
        };
        let annotations: Vec<Option<Vec<u16>>> = match choices {
            Some(choices) => choices
                .senses
                .iter()
                .map(|sense| sense.pos.as_ref().map(|pos| utf16(&format!("({pos})"))))
                .collect(),
            None => vec![None; row_count],
        };
        let auxiliary: Vec<Option<AuxiliaryText>> = match choices {
            Some(_) => vec![None; row_count],
            None => items
                .iter()
                .map(|candidate| {
                    let code = candidate.auxiliary.as_deref()?;
                    let typed = candidate.auxiliary_typed.as_deref().unwrap_or_default();
                    // 和常规候选窗口一样：两头补 `[` `]`，已经敲上的那几位画下划线。
                    let typed = match code.get(..typed.len()) {
                        Some(head) if !typed.is_empty() && head.eq_ignore_ascii_case(typed) => head,
                        _ => "",
                    };
                    Some(AuxiliaryText {
                        text: utf16(&format!("[{code}]")),
                        typed_width: self.index_width(hdc, &utf16(typed)),
                    })
                })
                .collect(),
        };
        let badges: Vec<Option<String>> = match choices {
            Some(_) => vec![None; row_count],
            None => items
                .iter()
                .enumerate()
                .map(|(index, candidate)| {
                    candidate
                        .display_and_hint()
                        .1
                        .map(str::to_owned)
                        .or_else(|| frame.badges.get(index).copied().flatten().map(String::from))
                })
                .collect(),
        };
        let label_width = labels
            .iter()
            .map(|label| self.index_width(hdc, label))
            .max()
            .unwrap_or(0);
        let annotation_width = annotations
            .iter()
            .flatten()
            .map(|annotation| self.index_width(hdc, annotation))
            .max()
            .unwrap_or(0);
        let badge_width = badges
            .iter()
            .flatten()
            .map(|badge| self.index_width(hdc, &utf16(badge)))
            .max()
            .unwrap_or(0);
        let badge_space = if badge_width > 0 {
            INDEX_GAP + badge_width
        } else {
            0
        };
        let text_width = (0..row_count)
            .map(|index| match &inline_texts[index] {
                Some(inline) => self.inline_width(hdc, inline),
                None => self.text_width(hdc, self.candidate_font, &texts[index]),
            })
            .max()
            .unwrap_or(0);
        let annotation_space = if annotation_width > 0 {
            INDEX_GAP + annotation_width
        } else {
            0
        };
        let auxiliary_width = auxiliary
            .iter()
            .flatten()
            .map(|auxiliary| self.index_width(hdc, &auxiliary.text))
            .max()
            .unwrap_or(0);
        let auxiliary_space = if auxiliary_width > 0 {
            INDEX_GAP + auxiliary_width
        } else {
            0
        };
        let mut cell_width = label_width
            + INDEX_GAP
            + text_width
            + annotation_space
            + auxiliary_space
            + badge_space
            + self.cell_padding * 2;
        let row_height = self.candidate_height.max(self.index_height) + self.cell_padding * 2;

        let columns = if choices.is_some() {
            1
        } else if frame.columns > 0 {
            frame.columns.min(items.len().max(1))
        } else if frame.layout == LayoutMode::Horizontal {
            items.len().max(1)
        } else {
            1
        };
        let rows = row_count.div_ceil(columns).max(1);
        // 展开成网格：每格按「展开后每个候选项的最大宽度」封顶，超出的候选截断加 `…`。
        let grid = frame.columns > 0 && columns > 1;
        if grid && self.max_cell_width > 0 {
            cell_width = cell_width.min(self.max_cell_width);
        }
        let grid_budget = (cell_width - self.cell_padding * 2 - badge_space).max(0);
        let display_texts: Vec<Vec<u16>> = texts
            .iter()
            .map(|text| {
                if grid {
                    self.fit_font_text(
                        hdc,
                        self.candidate_font,
                        &String::from_utf16_lossy(text),
                        grid_budget,
                    )
                } else {
                    text.clone()
                }
            })
            .collect();
        let content_width = cell_width * columns as i32;
        let content_height = row_height * rows as i32 + self.row_gap * (rows as i32 - 1).max(0);

        // 页码一直显示（只有一页也画 `1/1`）：底部那一行的位置总在，窗口高度不会跟着页数跳。
        let page_text = (choices.is_none() && !frame.hide_page)
            .then(|| format!("{}/{}", frame.page + 1, frame.page_count));
        let page_width = page_text
            .as_deref()
            .map(|text| self.text_width(hdc, self.index_font, &utf16(text)))
            .unwrap_or(0);
        // 翻译 Tip：按段画（词性斜体、释义分色）。
        let tip_specs: Vec<(String, TipTone, bool)> = match choices {
            Some(_) => Vec::new(),
            None => tip_specs(frame),
        };

        let padding = self.padding;
        let min_width = (self.style.min_width.max(0.0).round() as i32).max(1);
        let min_content = (min_width - padding * 2).max(0);
        let notice_text = frame.notice.clone().unwrap_or_default();
        // 额外内容与在线翻译也要放得下：窗口按最长的提示行加宽，而不是一律截断。
        let hints: Vec<(String, Option<String>)> = if choices.is_some() {
            Vec::new()
        } else {
            frame
                .hints
                .iter()
                .enumerate()
                .map(|(index, hint)| {
                    let badge = frame
                        .hint_badges
                        .get(index)
                        .cloned()
                        .flatten()
                        .filter(|badge| !badge.is_empty());
                    (hint.clone(), badge)
                })
                .collect()
        };
        let hints_width = hints
            .iter()
            .map(|(hint, badge)| {
                let mut width = self.text_width(hdc, self.tip_font, &utf16(hint));
                if let Some(badge) = badge {
                    width += INDEX_GAP + self.index_width(hdc, &utf16(badge));
                }
                width
            })
            .max()
            .unwrap_or(0);
        // 在线翻译：前缀只画在第一行，正文显式 `\n` 分行。
        let online_spec: Option<(String, Vec<String>, bool)> = frame
            .online
            .as_ref()
            .filter(|_| choices.is_none())
            .map(|line| {
                let (prefix, done) = match line.state {
                    OnlineState::Waiting => ("在线 ".to_owned(), false),
                    OnlineState::Done => ("在线 ".to_owned(), true),
                    OnlineState::Failed => ("在线翻译失败：".to_owned(), false),
                };
                (
                    prefix,
                    line.text.split('\n').map(str::to_owned).collect(),
                    done,
                )
            });
        let online_width = online_spec
            .as_ref()
            .map(|(prefix, lines, _)| {
                let prefix_width = self.text_width(hdc, self.tip_font, &utf16(prefix));
                lines
                    .iter()
                    .enumerate()
                    .map(|(index, line)| {
                        self.text_width(hdc, self.tip_font, &utf16(line))
                            + if index == 0 { prefix_width } else { 0 }
                    })
                    .max()
                    .unwrap_or(0)
            })
            .unwrap_or(0);
        let tip_width: i32 = tip_specs
            .iter()
            .map(|(text, _, italic)| {
                let font = if *italic {
                    self.tip_italic_font
                } else {
                    self.tip_font
                };
                self.text_width(hdc, font, &utf16(text))
            })
            .sum();
        let base_content = {
            let extra_cap = self.extra_max_width.max(min_content);
            let tip_width = tip_width.min(extra_cap);
            let footer_width = if compact {
                tip_width
            } else {
                tip_width
                    + if tip_width > 0 && page_text.is_some() {
                        INDEX_GAP
                    } else {
                        0
                    }
                    + page_width
            };
            content_width
                .max(top_width)
                .max(page_width)
                .max(min_content)
                .max(
                    self.text_width(hdc, self.tip_font, &utf16(&notice_text))
                        .min(extra_cap),
                )
                .max(hints_width.min(extra_cap))
                .max(online_width.min(extra_cap))
                .max(footer_width)
        };
        let mut footer_height = 0;
        let mut top_height = top_line_height;
        if compact {
            if !tip_specs.is_empty() {
                top_height = top_height.max(self.tip_height + self.row_gap);
            }
        } else if !tip_specs.is_empty() || page_text.is_some() {
            // 底部一行高恒定为「Tip 与序号里高的那个」，单页 / 多页都占同样的位置。
            footer_height = self.tip_height.max(self.index_height) + self.row_gap;
        }

        // 顶部提示行（脚本消息 / 升级提示）：拼音（或词条）下面单独一行。
        let notice_display = if notice_text.is_empty() {
            String::new()
        } else {
            self.fit_text(hdc, &notice_text, base_content)
        };
        if !notice_display.is_empty() {
            top_height += self.tip_height + self.row_gap;
        }
        // 在线翻译（可多行）与额外按键提示（多行）：跟在 Tip 行后面，远离候选那一侧。
        let online_height = online_spec
            .as_ref()
            .map(|(_, lines, _)| lines.len() as i32 * self.tip_height + self.row_gap)
            .unwrap_or(0);
        let hints_height = hints.len() as i32 * (self.tip_height + self.row_gap);
        let block_height = footer_height + online_height + hints_height;

        let width = base_content.max(top_width).max(page_width);
        layout.width = (width + padding * 2).max(min_width);
        layout.height = padding * 2 + top_height + content_height + block_height;

        let cells_top = if reverse {
            padding + block_height
        } else {
            padding + top_height
        };
        if show_top {
            let top = if reverse {
                layout.height - padding - self.pinyin_height
            } else {
                padding
            };
            let mut pieces = Vec::with_capacity(top_pieces.len());
            let mut left = padding;
            for ((text, style), width) in top_pieces.iter().zip(&top_widths) {
                pieces.push(PreeditPiece {
                    text: utf16(text),
                    rect: RECT {
                        left,
                        top,
                        right: left + width,
                        bottom: top + self.pinyin_height,
                    },
                    style: *style,
                });
                left += width;
            }
            // 光标：`frame.cursor` 按 `preedit` 拼起来的字符数算，落在它前面。
            let mut caret_left = padding;
            let mut remaining = frame.cursor;
            for ((text, _), width) in top_pieces.iter().zip(&top_widths) {
                let count = text.chars().count();
                if remaining <= count {
                    let prefix: String = text.chars().take(remaining).collect();
                    caret_left += self.text_width(hdc, self.pinyin_font, &utf16(&prefix));
                    break;
                }
                remaining -= count;
                caret_left += width;
            }
            layout.preedit = Some(PreeditLine {
                pieces,
                caret: Some(RECT {
                    left: caret_left,
                    top,
                    right: caret_left + self.caret_width,
                    bottom: top + self.pinyin_height,
                }),
            });
        }
        if !notice_display.is_empty() {
            let top = if reverse {
                layout.height - padding - self.pinyin_height - self.tip_height - self.row_gap
            } else {
                padding + top_line_height
            };
            layout.notice = Some(Text {
                text: utf16(&notice_display),
                rect: RECT {
                    left: padding,
                    top,
                    right: layout.width - padding,
                    bottom: top + self.tip_height,
                },
            });
        }
        layout.cells = (0..row_count)
            .map(|index| {
                let row = if reverse {
                    row_count - 1 - index
                } else {
                    index / columns
                };
                let column = if reverse { 0 } else { index % columns };
                let left = padding + column as i32 * cell_width;
                let top = cells_top + row as i32 * (row_height + self.row_gap);
                let rect = RECT {
                    left,
                    top,
                    right: left + cell_width,
                    bottom: top + row_height,
                };
                Cell {
                    index,
                    rect,
                    label: labels[index].clone(),
                    text: display_texts[index].clone(),
                    inline: inline_texts[index]
                        .clone()
                        .filter(|_| display_texts[index] == texts[index]),
                    auxiliary: auxiliary[index].clone(),
                    badge: badges[index].clone(),
                    annotation: annotations[index].clone(),
                }
            })
            .collect();

        // Tip / 页码 / 在线翻译 / 按键提示：正常排法在候选下面（Tip 最靠近候选），
        // 反向排法在候选上面（同样让 Tip 最靠近候选）。
        let block_top = if reverse {
            padding
        } else {
            cells_top + content_height + self.row_gap
        };
        if compact {
            if !tip_specs.is_empty() {
                let budget =
                    (base_content - top_width - if show_top { INDEX_GAP } else { 0 }).max(0);
                let (mut pieces, tip_width) = self.tip_pieces(hdc, &tip_specs, 0, padding, budget);
                // 紧凑横排：Tip 靠右画在拼音行上。
                let shift = layout.width - padding - tip_width;
                for piece in &mut pieces {
                    piece.rect.left += shift;
                    piece.rect.right += shift;
                }
                layout.tip = pieces;
            }
            if let Some(text) = page_text {
                let top = cells_top + (row_height - self.index_height).max(0) / 2;
                layout.page = Some(Text {
                    text: utf16(&text),
                    rect: RECT {
                        left: layout.width - padding - page_width,
                        top,
                        right: layout.width - padding,
                        bottom: top + self.index_height,
                    },
                });
            }
        } else {
            let tip_top = if reverse {
                block_top + hints_height + online_height
            } else {
                block_top
            };
            let budget =
                (base_content - page_width - if page_text.is_some() { INDEX_GAP } else { 0 })
                    .max(0);
            layout.tip = self.tip_pieces(hdc, &tip_specs, padding, tip_top, budget).0;
            if let Some(text) = page_text {
                let top =
                    tip_top + (self.tip_height.max(self.index_height) - self.index_height).max(0);
                layout.page = Some(Text {
                    text: utf16(&text),
                    rect: RECT {
                        left: layout.width - padding - page_width,
                        top,
                        right: layout.width - padding,
                        bottom: top + self.index_height,
                    },
                });
            }
        }
        // 在线翻译 / 按键提示：紧跟在 Tip / 页码那一行外侧（紧凑布局没有那一行，就直接在候选下面）。
        let online_top = if compact {
            block_top
        } else if reverse {
            block_top + hints_height
        } else {
            block_top + footer_height
        };
        if let Some((prefix, lines, done)) = &online_spec {
            let prefix_width = self.text_width(hdc, self.tip_font, &utf16(prefix));
            let mut line_texts = Vec::with_capacity(lines.len());
            for (index, line) in lines.iter().enumerate() {
                let offset = if index == 0 { prefix_width } else { 0 };
                let budget = (base_content - offset).max(0);
                let top = online_top + index as i32 * self.tip_height;
                line_texts.push(Text {
                    text: self.fit_font_text(hdc, self.tip_font, line, budget),
                    rect: RECT {
                        left: padding + offset,
                        top,
                        right: layout.width - padding,
                        bottom: top + self.tip_height,
                    },
                });
            }
            layout.online = Some(OnlineText {
                prefix: Some(Text {
                    text: utf16(prefix),
                    rect: RECT {
                        left: padding,
                        top: online_top,
                        right: padding + prefix_width,
                        bottom: online_top + self.tip_height,
                    },
                }),
                lines: line_texts,
                done: *done,
            });
        }
        let mut hint_top = if compact {
            block_top + online_height
        } else if reverse {
            block_top
        } else {
            block_top + footer_height + online_height
        };
        for (hint, badge) in &hints {
            let badge_text = badge.as_deref().map(utf16);
            let badge_width = badge_text
                .as_ref()
                .map(|badge| self.index_width(hdc, badge))
                .unwrap_or(0);
            let badge_space = if badge_width > 0 {
                INDEX_GAP + badge_width
            } else {
                0
            };
            let text = self.fit_font_text(
                hdc,
                self.tip_font,
                hint,
                (base_content - badge_space).max(0),
            );
            let text_width = self.text_width(hdc, self.tip_font, &text);
            let badge = badge_text.map(|text| Text {
                text,
                rect: RECT {
                    left: padding + text_width + INDEX_GAP,
                    top: hint_top + (self.tip_height - self.index_height).max(0) / 2,
                    right: layout.width - padding,
                    bottom: hint_top
                        + (self.tip_height - self.index_height).max(0) / 2
                        + self.index_height,
                },
            });
            layout.hints.push(HintLine {
                text: Text {
                    text,
                    rect: RECT {
                        left: padding,
                        top: hint_top,
                        right: layout.width - padding,
                        bottom: hint_top + self.tip_height,
                    },
                },
                badge,
            });
            hint_top += self.tip_height + self.row_gap;
        }

        // 右侧键位映射面板（u 模式符号窗口）：把辅助窗口合进同一扇窗，中间一条竖直分隔线。
        layout.content_width = layout.width;
        if let Some(aux) = &frame.symbol_aux {
            let left_height = layout.height;
            let cell = self.key_map_cell.max(1);
            let pitch = (cell - 1).max(1);
            let stagger = cell / 2;
            let span = |count: usize| count as i32 * cell - count.saturating_sub(1) as i32;
            let mut content_width = cell;
            for (row, caps) in aux.rows.iter().enumerate() {
                content_width = content_width.max(span(caps.len()) + row as i32 * stagger);
            }
            let footer = aux
                .footer
                .as_deref()
                .filter(|footer| !footer.trim().is_empty());
            let rows = aux.rows.len().max(1) as i32;
            let panel_width = content_width + self.padding * 2;
            let panel_height = rows * cell - (rows - 1) + self.padding * 2;
            let gap = (self.padding / 2).max(4);
            let separator_left = layout.width + gap;
            let panel_left = separator_left + 1 + gap;
            let panel_top = self.padding;
            let cells: Vec<SymbolCell> = aux
                .rows
                .iter()
                .enumerate()
                .flat_map(|(row, caps)| {
                    caps.iter().enumerate().map(move |(column, cap)| {
                        let left = panel_left
                            + self.padding
                            + column as i32 * pitch
                            + row as i32 * stagger;
                        let top = panel_top + self.padding + row as i32 * pitch;
                        SymbolCell {
                            rect: RECT {
                                left,
                                top,
                                right: left + cell,
                                bottom: top + cell,
                            },
                            key: utf16(&cap.key),
                            shifted: utf16(&cap.shifted),
                            mapping: utf16(&cap.mapping),
                        }
                    })
                })
                .collect();
            let footer_texts = if let Some(footer) = footer {
                // 放在最后一排（Z 那一排）左边、被半格错开留出的空白里；最多换 3 行。
                let blank_left = panel_left + self.padding + 1;
                let blank_right = panel_left + self.padding + (rows - 1) * stagger - 2;
                let blank_width = (blank_right - blank_left).max(0);
                let row_top = panel_top + self.padding + (rows - 1) * pitch;
                let mut lines =
                    self.wrap_font_text(hdc, self.key_map_footer_font, footer, blank_width);
                if lines.len() > 3 {
                    lines.truncate(3);
                    let third = format!("{}…", lines[2]);
                    lines[2] = String::from_utf16_lossy(&self.fit_font_text(
                        hdc,
                        self.key_map_footer_font,
                        &third,
                        blank_width,
                    ));
                }
                // 以最后一排第一格（Z 键）为基准垂直居中。
                let last_row_len = aux.rows.last().map(|caps| caps.len()).unwrap_or(0);
                let z_rect = cells
                    .get(cells.len().saturating_sub(last_row_len))
                    .map(|cell| cell.rect);
                let block = lines.len() as i32 * self.key_map_footer_height;
                let top = z_rect
                    .map(|rect| rect.top + ((rect.bottom - rect.top) - block).max(0) / 2)
                    .unwrap_or(row_top);
                lines
                    .into_iter()
                    .enumerate()
                    .map(|(index, line)| Text {
                        text: utf16(&line),
                        rect: RECT {
                            left: blank_left,
                            top: top + index as i32 * self.key_map_footer_height,
                            right: blank_right,
                            bottom: top + (index as i32 + 1) * self.key_map_footer_height,
                        },
                    })
                    .collect()
            } else {
                Vec::new()
            };
            layout.symbol_aux = Some(SymbolPanel {
                separator: RECT {
                    left: separator_left,
                    top: self.padding,
                    right: separator_left + 1,
                    bottom: panel_top + panel_height - self.padding,
                },
                cells,
                footer: footer_texts,
            });
            layout.width = panel_left + panel_width + self.padding;
            layout.height = layout.height.max(panel_top + panel_height + self.padding);
            // 分隔线从窗口最上沿画到最下沿（与窗口相接），不跟着面板内容留内边距。
            if let Some(panel) = &mut layout.symbol_aux {
                panel.separator.top = 0;
                panel.separator.bottom = layout.height;
            }
            // 反向排列时左侧内容原本按旧高度贴底：整体下移，让拼音行继续贴着窗口底部。
            if reverse && layout.height > left_height {
                let shift = layout.height - left_height;
                shift_left_content(&mut layout, shift);
            }
        } else if let Some(help) = &frame.v_help {
            // 说明面板（u 模式提示 / V 模式 / 高级计算）：和右侧键位映射同一套摆法（分隔线 + 右侧一栏文字）。
            let left_height = layout.height;
            let gap = (self.padding / 2).max(4);
            let inner_gap = self.row_gap.max(2);
            let title_height = self.candidate_height;
            let body_height = self.tip_height;
            let mut body_lines = Vec::new();
            for paragraph in &help.paragraphs {
                body_lines.extend(self.wrap_font_text(
                    hdc,
                    self.tip_font,
                    paragraph,
                    self.help_text_width,
                ));
            }
            let footer_lines = help.footer.as_deref().map_or_else(Vec::new, |footer| {
                self.wrap_font_text(hdc, self.tip_font, footer, self.help_text_width)
            });
            let title_width = self.text_width(hdc, self.candidate_font, &utf16(&help.title));
            let text_width = body_lines
                .iter()
                .chain(footer_lines.iter())
                .map(|line| self.text_width(hdc, self.tip_font, &utf16(line)))
                .fold(title_width, i32::max);
            let panel_width = (text_width + self.padding * 2).max(self.help_min_width);
            let separator_left = layout.width + gap;
            let panel_left = separator_left + 1 + gap;
            let panel_top = self.padding;
            let text_rect = |top: i32, height: i32| RECT {
                left: panel_left + self.padding,
                top,
                right: panel_left + panel_width - self.padding,
                bottom: top + height,
            };
            let mut y = panel_top + self.padding;
            let title_top = y;
            y += title_height;
            let body: Vec<Text> = if body_lines.is_empty() {
                Vec::new()
            } else {
                y += inner_gap;
                let body_top = y;
                y += body_lines.len() as i32 * body_height;
                body_lines
                    .into_iter()
                    .enumerate()
                    .map(|(index, line)| Text {
                        text: utf16(&line),
                        rect: text_rect(body_top + index as i32 * body_height, body_height),
                    })
                    .collect()
            };
            let footer: Vec<Text> = if footer_lines.is_empty() {
                Vec::new()
            } else {
                y += inner_gap;
                let footer_top = y;
                y += footer_lines.len() as i32 * body_height;
                footer_lines
                    .into_iter()
                    .enumerate()
                    .map(|(index, line)| Text {
                        text: utf16(&line),
                        rect: text_rect(footer_top + index as i32 * body_height, body_height),
                    })
                    .collect()
            };
            let panel_height = (y - panel_top) + self.padding;
            layout.v_help = Some(HelpPanel {
                separator: RECT {
                    left: separator_left,
                    top: self.padding,
                    right: separator_left + 1,
                    bottom: panel_top + panel_height - self.padding,
                },
                title: Text {
                    text: utf16(&help.title),
                    rect: text_rect(title_top, title_height),
                },
                body,
                footer,
            });
            layout.width = panel_left + panel_width + self.padding;
            layout.height = layout.height.max(panel_top + panel_height + self.padding);
            // 分隔线从窗口最上沿画到最下沿（与窗口相接）。
            if let Some(panel) = &mut layout.v_help {
                panel.separator.top = 0;
                panel.separator.bottom = layout.height;
            }
            if reverse && layout.height > left_height {
                let shift = layout.height - left_height;
                shift_left_content(&mut layout, shift);
            }
        }
        layout
    }

    /// 当前高亮条的位置：竖排铺满整行，其余按候选格。
    ///
    /// 右侧有面板（u 模式的键位映射 / V 模式说明）时，竖排高亮条从窗口左沿往里 `SIDE_INSET`
    /// 物理像素起、到分隔线往左 `SIDE_INSET` 物理像素止，两边留白一样宽。
    pub(crate) fn highlight_rect(&self, layout: &Layout, frame: &Frame) -> Option<RECT> {
        let vertical = frame.layout == LayoutMode::Vertical && frame.columns == 0;
        let separator = layout.side_separator_left();
        layout
            .cells
            .iter()
            .find(|cell| cell.index == frame.highlight)
            .map(|cell| {
                if vertical && let Some(separator) = separator {
                    return RECT {
                        left: SIDE_INSET,
                        top: cell.rect.top,
                        right: (separator - SIDE_INSET).max(SIDE_INSET + 1),
                        bottom: cell.rect.bottom,
                    };
                }
                highlight_rect(cell.rect, layout.content_width, self.padding, vertical)
            })
    }

    /// 键位映射格子边框：四条 1 像素线。
    fn draw_cell_frame(&self, hdc: HDC, rect: RECT, brush: HBRUSH) {
        unsafe {
            FillRect(
                hdc,
                &RECT {
                    left: rect.left,
                    top: rect.top,
                    right: rect.right,
                    bottom: rect.top + 1,
                },
                brush,
            );
            FillRect(
                hdc,
                &RECT {
                    left: rect.left,
                    top: rect.bottom - 1,
                    right: rect.right,
                    bottom: rect.bottom,
                },
                brush,
            );
            FillRect(
                hdc,
                &RECT {
                    left: rect.left,
                    top: rect.top,
                    right: rect.left + 1,
                    bottom: rect.bottom,
                },
                brush,
            );
            FillRect(
                hdc,
                &RECT {
                    left: rect.right - 1,
                    top: rect.top,
                    right: rect.right,
                    bottom: rect.bottom,
                },
                brush,
            );
        }
    }

    /// 键盘格：键名 + 上方 Shift 符号 + 下方普通符号（u 模式符号窗口）。
    #[allow(clippy::too_many_arguments)]
    fn draw_key_map_cell(
        &self,
        hdc: HDC,
        style: &CandidateStyle,
        cell: &SymbolCell,
        fallback: Option<HFONT>,
        fallback_first: bool,
        inset: i32,
        brush: HBRUSH,
    ) {
        let rect = cell.rect;
        self.draw_cell_frame(hdc, rect, brush);
        self.with_font(hdc, self.key_map_label_font, || {
            unsafe { SetTextColor(hdc, rgb(over(style.badge, style.background))) };
            text_out(
                hdc,
                &Text {
                    text: cell.key.clone(),
                    rect: RECT {
                        left: rect.left + inset,
                        top: rect.top + inset,
                        right: rect.right,
                        bottom: rect.bottom,
                    },
                },
            );
        });
        for (text, top) in [
            (&cell.shifted, rect.top + inset),
            (
                &cell.mapping,
                rect.bottom - inset - self.key_map_font_height,
            ),
        ] {
            if text.is_empty() {
                continue;
            }
            let font = self.pick_key_map_font(hdc, text, fallback, fallback_first);
            self.with_font(hdc, font, || {
                unsafe { SetTextColor(hdc, rgb(over(style.text, style.background))) };
                let width = self.text_width(hdc, font, text);
                let left = rect.left + (rect.right - rect.left - width).max(0) / 2;
                text_out(
                    hdc,
                    &Text {
                        text: text.clone(),
                        rect: RECT {
                            left,
                            top,
                            right: rect.right,
                            bottom: top + self.key_map_font_height,
                        },
                    },
                );
            });
        }
    }

    /// 把一帧画到画布上（背景由调用方先铺）。`highlight` 由调用方给（可做滑动动画）。
    pub(crate) fn paint(
        &self,
        canvas: &mut Canvas,
        layout: &Layout,
        frame: &Frame,
        style: &CandidateStyle,
        highlight: Option<RECT>,
    ) {
        let hdc = canvas.dc();
        unsafe { SetBkMode(hdc, TRANSPARENT) };
        // GDI 只认 RGB：半透明的主题色先按 alpha 混到底色 / 高亮条上再画。
        let paper = style.background;
        let highlight_fill = over(style.highlight, paper);
        if let Some(rect) = highlight {
            fill_rect(hdc, rect, highlight_fill);
        }
        if let Some(preedit) = &layout.preedit {
            for piece in &preedit.pieces {
                let color = match piece.style {
                    PreeditStyle::Typed => over(style.pinyin, paper),
                    // 被纠错改掉的字母：加删除线，用候选窗口额外内容色。
                    PreeditStyle::Struck => over(style.extra, paper),
                    PreeditStyle::Rest => over(style.badge, paper),
                };
                self.with_font(hdc, self.pinyin_font, || {
                    unsafe { SetTextColor(hdc, rgb(color)) };
                    text_out(
                        hdc,
                        &Text {
                            text: piece.text.clone(),
                            rect: piece.rect,
                        },
                    );
                });
                // 拼写纠错里被改掉的原字母：贯穿文字中部画删除线。
                if piece.style == PreeditStyle::Struck {
                    let middle = piece.rect.top + (piece.rect.bottom - piece.rect.top) / 2;
                    fill_rect(
                        hdc,
                        RECT {
                            left: piece.rect.left,
                            top: middle,
                            right: piece.rect.right,
                            bottom: middle + 1,
                        },
                        color,
                    );
                }
            }
            if let Some(caret) = preedit.caret {
                fill_rect(hdc, caret, over(style.pinyin_caret, paper));
            }
        }
        for cell in &layout.cells {
            let highlighted = cell.index == frame.highlight;
            let base = if highlighted { highlight_fill } else { paper };
            let (text_color, index_color) = if highlighted {
                (
                    over(style.highlight_text, base),
                    over(style.highlight_index, base),
                )
            } else {
                (over(style.text, base), over(style.index, base))
            };
            let index_rect = RECT {
                left: cell.rect.left + self.cell_padding,
                top: cell.rect.top + self.cell_padding,
                right: cell.rect.right,
                bottom: cell.rect.bottom,
            };
            self.with_font(hdc, self.index_font, || {
                unsafe { SetTextColor(hdc, rgb(index_color)) };
                text_out(
                    hdc,
                    &Text {
                        text: cell.label.clone(),
                        rect: index_rect,
                    },
                );
            });
            let text_left =
                cell.rect.left + self.cell_padding + self.index_width(hdc, &cell.label) + INDEX_GAP;
            let text_width = self.cell_text_width(hdc, cell);
            let text_rect = RECT {
                left: text_left,
                top: cell.rect.top + self.cell_padding,
                right: cell.rect.right - self.cell_padding,
                bottom: cell.rect.bottom,
            };
            if let Some(inline) = &cell.inline {
                let mut left = text_left;
                for span in inline {
                    let font = if span.translate {
                        self.tip_font
                    } else {
                        self.candidate_font
                    };
                    let color = if span.fresh {
                        over(style.tip_fresh, base)
                    } else {
                        text_color
                    };
                    self.with_font(hdc, font, || {
                        unsafe { SetTextColor(hdc, rgb(color)) };
                        text_out(
                            hdc,
                            &Text {
                                text: span.text.clone(),
                                rect: RECT {
                                    left,
                                    top: text_rect.top,
                                    right: text_rect.right,
                                    bottom: text_rect.bottom,
                                },
                            },
                        );
                    });
                    left += self.text_width(hdc, font, &span.text);
                }
            } else {
                self.with_font(hdc, self.candidate_font, || {
                    unsafe { SetTextColor(hdc, rgb(text_color)) };
                    text_out(
                        hdc,
                        &Text {
                            text: cell.text.clone(),
                            rect: text_rect,
                        },
                    );
                });
            }
            if let Some(annotation) = &cell.annotation {
                let annotation_left = text_left + text_width + INDEX_GAP;
                let annotation_rect = RECT {
                    left: annotation_left,
                    top: cell.rect.top + self.cell_padding,
                    right: cell.rect.right - self.cell_padding,
                    bottom: cell.rect.bottom,
                };
                self.with_font(hdc, self.index_font, || {
                    unsafe { SetTextColor(hdc, rgb(over(GLOSS, base))) };
                    text_out(
                        hdc,
                        &Text {
                            text: annotation.clone(),
                            rect: annotation_rect,
                        },
                    );
                });
            }
            if let Some(auxiliary) = &cell.auxiliary {
                let auxiliary_left = text_left + text_width + INDEX_GAP;
                let auxiliary_rect = RECT {
                    left: auxiliary_left,
                    top: cell.rect.top + self.cell_padding,
                    right: cell.rect.right - self.cell_padding,
                    bottom: cell.rect.bottom,
                };
                self.with_font(hdc, self.index_font, || {
                    unsafe { SetTextColor(hdc, rgb(index_color)) };
                    text_out(
                        hdc,
                        &Text {
                            text: auxiliary.text.clone(),
                            rect: auxiliary_rect,
                        },
                    );
                    // 已经敲上的那几位画下划线（`[` 不参与）。
                    if auxiliary.typed_width > 0 {
                        let mut metrics = TEXTMETRICW::default();
                        let ok = unsafe { GetTextMetricsW(hdc, &mut metrics) }.as_bool();
                        let height = if ok { metrics.tmHeight } else { 16 };
                        let top = auxiliary_rect.top
                            + ((auxiliary_rect.bottom - auxiliary_rect.top) - height).max(0) / 2;
                        let left = auxiliary_rect.left + self.index_width(hdc, &utf16("["));
                        fill_rect(
                            hdc,
                            RECT {
                                left,
                                top: top + height - 1,
                                right: left + auxiliary.typed_width,
                                bottom: top + height,
                            },
                            index_color,
                        );
                    }
                });
            }
            if let Some(badge) = &cell.badge {
                let badge_text = utf16(badge);
                let mut badge_left = text_left + text_width + INDEX_GAP;
                if let Some(auxiliary) = &cell.auxiliary {
                    badge_left +=
                        self.text_width(hdc, self.index_font, &auxiliary.text) + INDEX_GAP;
                }
                let badge_rect = RECT {
                    left: badge_left,
                    top: cell.rect.top + self.cell_padding,
                    right: cell.rect.right - self.cell_padding,
                    bottom: cell.rect.bottom,
                };
                self.with_font(hdc, self.index_font, || {
                    unsafe { SetTextColor(hdc, rgb(over(style.badge, base))) };
                    text_out(
                        hdc,
                        &Text {
                            text: badge_text,
                            rect: badge_rect,
                        },
                    );
                });
            }
        }
        for piece in &layout.tip {
            let color = match piece.tone {
                TipTone::Meta => over(style.tip_meta, paper),
                TipTone::Fresh => over(style.tip_fresh, paper),
                TipTone::Learned => over(style.tip_learned, paper),
                TipTone::Text => over(style.text, paper),
            };
            let font = if piece.italic {
                self.tip_italic_font
            } else {
                self.tip_font
            };
            self.with_font(hdc, font, || {
                unsafe { SetTextColor(hdc, rgb(color)) };
                text_out(
                    hdc,
                    &Text {
                        text: piece.text.clone(),
                        rect: piece.rect,
                    },
                );
            });
        }
        if let Some(text) = &layout.page {
            self.with_font(hdc, self.index_font, || {
                unsafe { SetTextColor(hdc, rgb(over(style.page_number, paper))) };
                text_out(hdc, text);
            });
        }
        if let Some(text) = &layout.notice {
            self.with_font(hdc, self.tip_font, || {
                unsafe { SetTextColor(hdc, rgb(over(GLOSS, paper))) };
                text_out(hdc, text);
            });
        }
        if let Some(online) = &layout.online {
            self.with_font(hdc, self.tip_font, || {
                unsafe { SetTextColor(hdc, rgb(over(style.tip_meta, paper))) };
                if let Some(prefix) = &online.prefix {
                    text_out(hdc, prefix);
                }
                unsafe {
                    SetTextColor(
                        hdc,
                        rgb(over(
                            if online.done {
                                style.extra
                            } else {
                                style.tip_meta
                            },
                            paper,
                        )),
                    );
                }
                for line in &online.lines {
                    text_out(hdc, line);
                }
            });
        }
        for hint in &layout.hints {
            self.with_font(hdc, self.tip_font, || {
                unsafe { SetTextColor(hdc, rgb(over(style.extra, paper))) };
                text_out(hdc, &hint.text);
            });
            if let Some(badge) = &hint.badge {
                self.with_font(hdc, self.index_font, || {
                    unsafe { SetTextColor(hdc, rgb(over(style.badge, paper))) };
                    text_out(hdc, badge);
                });
            }
        }
        if let Some(panel) = &layout.symbol_aux {
            let line_color = over(style.badge, paper);
            let brush = unsafe { CreateSolidBrush(rgb(line_color)) };
            unsafe {
                FillRect(hdc, &panel.separator, brush);
            }
            let fallback_family = frame
                .symbol_aux
                .as_ref()
                .and_then(|aux| aux.fallback_family.as_deref())
                .map(str::trim)
                .filter(|family| !family.is_empty());
            let mut fallback_font = None;
            let fallback = match fallback_family {
                Some(family) => {
                    let font = make_font(self.key_map_font_height, FW_NORMAL, family, false);
                    fallback_font = Some(font);
                    Some(font)
                }
                None => None,
            };
            let fallback_first = frame
                .symbol_aux
                .as_ref()
                .is_some_and(|aux| aux.fallback_first);
            let inset = ((self.key_map_cell as f32 * KEY_MAP_INSET_RATIO).round() as i32).max(2);
            for cell in &panel.cells {
                self.draw_key_map_cell(hdc, style, cell, fallback, fallback_first, inset, brush);
            }
            for footer in &panel.footer {
                self.with_font(hdc, self.key_map_footer_font, || {
                    unsafe { SetTextColor(hdc, rgb(line_color)) };
                    text_out(hdc, footer);
                });
            }
            unsafe {
                let _ = DeleteObject(brush.into());
            }
            if let Some(font) = fallback_font {
                unsafe {
                    let _ = DeleteObject(font.into());
                }
            }
        }
        if let Some(panel) = &layout.v_help {
            // 分隔线与常规窗口那扇说明窗口的观感对齐：标题用候选色，正文用额外内容色，退出提示用角标色。
            fill_rect(hdc, panel.separator, over(style.badge, paper));
            self.with_font(hdc, self.candidate_font, || {
                unsafe { SetTextColor(hdc, rgb(over(style.text, paper))) };
                text_out(hdc, &panel.title);
            });
            self.with_font(hdc, self.tip_font, || {
                unsafe { SetTextColor(hdc, rgb(over(style.extra, paper))) };
                for line in &panel.body {
                    text_out(hdc, line);
                }
                unsafe { SetTextColor(hdc, rgb(over(style.badge, paper))) };
                for line in &panel.footer {
                    text_out(hdc, line);
                }
            });
        }
        unsafe {
            let _ = GdiFlush();
        }
    }
}

impl Drop for Resources {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.candidate_font.into());
            let _ = DeleteObject(self.index_font.into());
            let _ = DeleteObject(self.tip_font.into());
            let _ = DeleteObject(self.tip_italic_font.into());
            let _ = DeleteObject(self.pinyin_font.into());
            let _ = DeleteObject(self.key_map_font.into());
            let _ = DeleteObject(self.key_map_label_font.into());
            let _ = DeleteObject(self.key_map_footer_font.into());
        }
    }
}

fn points_to_px(points: f32, dpi: u32) -> i32 {
    (points * dpi as f32 / 72.0).round() as i32
}

fn make_font(height: i32, weight: i32, family: &str, italic: bool) -> HFONT {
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
            u32::from(italic),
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

/// 音节纠错候选的字内分段：纠正的字与读音用翻译 Tip 未学习色，读音用翻译字体。
fn inline_text(candidate: &Candidate) -> Option<Vec<InlineText>> {
    let marks = candidate.syllable_correction.as_ref()?;
    if marks.is_empty() {
        return None;
    }
    let chars: Vec<char> = candidate.display_text().chars().collect();
    let mut spans = Vec::new();
    let mut cursor = 0usize;
    for mark in marks {
        if mark.char_index >= chars.len() || mark.char_index < cursor {
            continue;
        }
        if mark.char_index > cursor {
            spans.push(InlineText {
                text: utf16(&chars[cursor..mark.char_index].iter().collect::<String>()),
                translate: false,
                fresh: false,
            });
        }
        spans.push(InlineText {
            text: utf16(&chars[mark.char_index].to_string()),
            translate: false,
            fresh: true,
        });
        spans.push(InlineText {
            text: utf16(&mark.pinyin),
            translate: true,
            fresh: true,
        });
        cursor = mark.char_index + 1;
    }
    if cursor < chars.len() {
        spans.push(InlineText {
            text: utf16(&chars[cursor..].iter().collect::<String>()),
            translate: false,
            fresh: false,
        });
    }
    (!spans.is_empty()).then_some(spans)
}

/// 右侧面板把窗口撑高时（竖排反向排列）：左侧内容整体下移，让拼音行继续贴着窗口底部。
fn shift_left_content(layout: &mut Layout, shift: i32) {
    let move_text = |text: &mut Text| {
        text.rect.top += shift;
        text.rect.bottom += shift;
    };
    if let Some(preedit) = &mut layout.preedit {
        for piece in &mut preedit.pieces {
            piece.rect.top += shift;
            piece.rect.bottom += shift;
        }
        if let Some(caret) = &mut preedit.caret {
            caret.top += shift;
            caret.bottom += shift;
        }
    }
    if let Some(text) = &mut layout.notice {
        move_text(text);
    }
    for cell in &mut layout.cells {
        cell.rect.top += shift;
        cell.rect.bottom += shift;
    }
    if let Some(text) = &mut layout.page {
        move_text(text);
    }
    for piece in &mut layout.tip {
        piece.rect.top += shift;
        piece.rect.bottom += shift;
    }
    if let Some(online) = &mut layout.online {
        if let Some(prefix) = &mut online.prefix {
            move_text(prefix);
        }
        for line in &mut online.lines {
            move_text(line);
        }
    }
    for hint in &mut layout.hints {
        move_text(&mut hint.text);
        if let Some(badge) = &mut hint.badge {
            move_text(badge);
        }
    }
}

/// 高亮条：竖排整行铺满（左右各缩进半个内边距，与常规候选窗口一致），其余按候选格。
fn highlight_rect(cell: RECT, width: i32, padding: i32, vertical: bool) -> RECT {
    if vertical {
        RECT {
            left: padding / 2,
            top: cell.top,
            right: width - padding / 2,
            bottom: cell.bottom,
        }
    } else {
        cell
    }
}

/// 翻译 Tip 的分段：`adj. sad; n. sorrow`，词性斜体、词性 / 分隔符 / 读音括号用 Meta 色，
/// 释义按词条学没学会上色。有 `tip_label`（以词定字模式）时优先显示标签，用候选项文本色。
fn tip_specs(frame: &Frame) -> Vec<(String, TipTone, bool)> {
    if let Some(label) = frame.tip_label.as_deref().filter(|label| !label.is_empty()) {
        return vec![(label.to_owned(), TipTone::Text, false)];
    }
    let Some(tip) = frame.tip.as_ref() else {
        return Vec::new();
    };
    let tone = if tip.learned {
        TipTone::Learned
    } else {
        TipTone::Fresh
    };
    let mut specs = Vec::new();
    for (index, sense) in tip.senses.iter().enumerate() {
        if index > 0 {
            specs.push(("; ".to_owned(), TipTone::Meta, false));
        }
        if let Some(pos) = &sense.pos {
            specs.push((format!("{pos} "), TipTone::Meta, true));
        }
        specs.push((sense.text.clone(), tone, false));
        if let Some(reading) = &sense.reading {
            specs.push((format!("({reading})"), TipTone::Meta, false));
        }
    }
    specs
}

/// 把带 alpha 的 `argb` 混到不透明底色 `base` 上，返回不透明色。
///
/// GDI 的 `COLORREF` 只认 RGB，特殊候选窗口也不做整窗透明，所以半透明的主题色
/// （高亮 `F0`、文字 `D8`…）先按 alpha 混到底色上再画，效果与常规候选窗口一致。
pub(crate) fn over(argb: u32, base: u32) -> u32 {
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

/// 填一个矩形（`argb` 是 `0xAARRGGBB`；调用方一般先按 [`over`] 混到底色上）。
fn fill_rect(hdc: HDC, rect: RECT, argb: u32) {
    let brush = unsafe { CreateSolidBrush(rgb(argb)) };
    unsafe {
        FillRect(hdc, &rect, brush);
        let _ = DeleteObject(brush.into());
    }
}

fn text_out(hdc: HDC, text: &Text) {
    if text.text.is_empty() {
        return;
    }
    let mut metrics = TEXTMETRICW::default();
    let ok = unsafe { GetTextMetricsW(hdc, &mut metrics) }.as_bool();
    let height = if ok { metrics.tmHeight } else { 16 };
    let y = text.rect.top + ((text.rect.bottom - text.rect.top) - height).max(0) / 2;
    let _ = unsafe { TextOutW(hdc, text.rect.left, y, &text.text) };
}

#[cfg(test)]
mod tests {
    use cloudime_core::{Candidate, CandidateKind, SyllableCorrectionMark};
    use cloudime_platform::input_schemes::{KeyCap, KeyMapLayout};
    use cloudime_platform::protocol::{CandidateStyle, Frame, PreeditKind, PreeditSegment};
    use cloudime_translate::{Sense, Tip};
    use windows::Win32::Graphics::Gdi::{GetDC, ReleaseDC};

    use super::{PreeditStyle, Resources, TipTone, highlight_rect, inline_text, over, rgb};

    #[test]
    fn argb_low_bytes_become_colorref() {
        // 0xAARRGGBB 的 R 落到 COLORREF 最低位。
        assert_eq!(
            rgb(0xFF33_CCFF),
            windows::Win32::Foundation::COLORREF(0x00FF_CC33)
        );
        assert_eq!(
            rgb(0xFFFF_FFFF),
            windows::Win32::Foundation::COLORREF(0x00FF_FFFF)
        );
    }

    /// 半透明的主题色按 alpha 混到底色上（GDI 画不出 alpha）。
    #[test]
    fn translucent_colors_are_blended_over_the_background() {
        assert_eq!(over(0xFF33_CCFF, 0xFFFF_FFFF), 0xFF33_CCFF);
        // 50% 黑压在白底上 = 中灰。
        assert_eq!(over(0x8000_0000, 0xFFFF_FFFF), 0xFF7F_7F7F);
        // 已透明的色就是底色。
        assert_eq!(over(0x0012_3456, 0xFFFF_FFFF), 0xFFFF_FFFF);
    }

    fn candidate(text: &str) -> Candidate {
        Candidate {
            text: text.to_owned(),
            display: None,
            kind: CandidateKind::Chinese,
            syllables: Vec::new(),
            reading: None,
            auxiliary: None,
            auxiliary_typed: None,
            syllable_correction: None,
        }
    }

    #[test]
    fn inline_correction_is_split_into_gdi_pieces() {
        let mut candidate = candidate("恪守");
        candidate.syllable_correction = Some(vec![SyllableCorrectionMark {
            char_index: 0,
            pinyin: "ke".to_owned(),
        }]);
        let pieces = inline_text(&candidate).unwrap();
        let texts: Vec<String> = pieces
            .iter()
            .map(|piece| String::from_utf16_lossy(&piece.text))
            .collect();
        assert_eq!(texts, ["恪", "ke", "守"]);
        assert!(pieces[0].fresh && !pieces[0].translate);
        assert!(pieces[1].fresh && pieces[1].translate);
        assert!(!pieces[2].fresh);
    }

    #[test]
    fn vertical_highlight_spans_the_row_like_the_regular_window() {
        let cell = windows::Win32::Foundation::RECT {
            left: 8,
            top: 10,
            right: 108,
            bottom: 40,
        };
        let rect = highlight_rect(cell, 124, 8, true);
        assert_eq!(
            (rect.left, rect.right, rect.top, rect.bottom),
            (4, 120, 10, 40)
        );
        let same = highlight_rect(cell, 124, 8, false);
        assert_eq!((same.left, same.right), (8, 108));
    }

    #[test]
    fn layout_gives_one_hit_region_per_candidate() {
        let resources = Resources::new(&CandidateStyle::default(), 96);
        let screen = unsafe { GetDC(None) };
        if screen.is_invalid() {
            return;
        }
        let frame = Frame {
            candidates: cloudime_core::CandidateList {
                items: vec![candidate("云朵"), candidate("云")],
            },
            ..Frame::default()
        };
        let layout = resources.layout(screen, &frame, false);
        unsafe {
            let _ = ReleaseDC(None, screen);
        }
        assert_eq!(layout.cell_count(), 2);
        assert!(layout.width > 0 && layout.height > 0);
    }

    #[test]
    fn display_hint_becomes_a_multi_char_badge() {
        let resources = Resources::new(&CandidateStyle::default(), 96);
        let screen = unsafe { GetDC(None) };
        if screen.is_invalid() {
            return;
        }
        let plain = Frame {
            candidates: cloudime_core::CandidateList {
                items: vec![candidate("林")],
            },
            ..Frame::default()
        };
        let mut hinted = candidate("林");
        hinted.display = Some("林 lin".to_owned());
        hinted.reading = Some("lin".to_owned());
        let hinted_frame = Frame {
            candidates: cloudime_core::CandidateList {
                items: vec![hinted],
            },
            ..Frame::default()
        };
        let plain_layout = resources.layout(screen, &plain, false);
        let hinted_layout = resources.layout(screen, &hinted_frame, false);
        unsafe {
            let _ = ReleaseDC(None, screen);
        }
        let cell = &hinted_layout.cells[0];
        assert_eq!(String::from_utf16_lossy(&cell.text), "林");
        assert_eq!(cell.badge.as_deref(), Some("lin"));
        let width = |cell: &super::Cell| cell.rect.right - cell.rect.left;
        assert!(
            width(cell) > width(&plain_layout.cells[0]),
            "多字符提示角标要计入候选格宽度"
        );
    }

    /// 页码一直显示（只有一页也画 `1/1`）；底部那一行的高度不随页数变。
    #[test]
    fn inline_correction_widens_and_splits_the_cell() {
        let resources = Resources::new(&CandidateStyle::default(), 96);
        let screen = unsafe { GetDC(None) };
        if screen.is_invalid() {
            return;
        }
        let text = "恪守输入法候选窗口测试文本";
        let plain = Frame {
            candidates: cloudime_core::CandidateList {
                items: vec![candidate(text)],
            },
            ..Frame::default()
        };
        let mut corrected = candidate(text);
        corrected.syllable_correction = Some(vec![SyllableCorrectionMark {
            char_index: 0,
            pinyin: "ke".to_owned(),
        }]);
        let marked = Frame {
            candidates: cloudime_core::CandidateList {
                items: vec![corrected],
            },
            ..Frame::default()
        };
        let plain_layout = resources.layout(screen, &plain, false);
        let marked_layout = resources.layout(screen, &marked, false);
        unsafe {
            let _ = ReleaseDC(None, screen);
        }
        let cell = &marked_layout.cells[0];
        assert_eq!(cell.inline.as_ref().map(Vec::len), Some(3));
        assert!(
            marked_layout.width > plain_layout.width,
            "纠正读音要占额外宽度：{} vs {}",
            marked_layout.width,
            plain_layout.width
        );
    }

    #[test]
    fn the_page_number_and_its_row_keep_the_window_height_stable() {
        let resources = Resources::new(&CandidateStyle::default(), 96);
        let screen = unsafe { GetDC(None) };
        if screen.is_invalid() {
            return;
        }
        let mut frame = Frame {
            candidates: cloudime_core::CandidateList {
                items: vec![candidate("云朵"), candidate("云")],
            },
            page_count: 1,
            ..Frame::default()
        };
        let single = resources.layout(screen, &frame, false);
        frame.page_count = 5;
        let many = resources.layout(screen, &frame, false);
        frame.hide_page = true;
        let hidden = resources.layout(screen, &frame, false);
        unsafe {
            let _ = ReleaseDC(None, screen);
        }
        assert_eq!(
            single
                .page
                .as_ref()
                .map(|page| String::from_utf16(&page.text).unwrap_or_default()),
            Some("1/1".to_owned()),
            "单页也要画页码"
        );
        assert_eq!(single.height, many.height, "页数不许改变窗口高度");
        assert_eq!(many.page.as_ref().map(|page| page.text.len()), Some(3));
        // 藏起页码时底部那一行就省掉了。
        assert!(hidden.page.is_none());
        assert!(hidden.height < single.height);
    }

    /// 拼音行：按段上色（已敲 / 剩余 / 纠错删除线）、用拼音字体与光标。
    #[test]
    fn the_pinyin_row_has_one_piece_per_segment_and_a_caret() {
        let resources = Resources::new(&CandidateStyle::default(), 96);
        let screen = unsafe { GetDC(None) };
        if screen.is_invalid() {
            return;
        }
        let frame = Frame {
            candidates: cloudime_core::CandidateList {
                items: vec![candidate("云")],
            },
            preedit: vec![
                PreeditSegment {
                    text: "ni".to_owned(),
                    kind: PreeditKind::Typed,
                },
                PreeditSegment {
                    text: "hao".to_owned(),
                    kind: PreeditKind::Rest,
                },
                PreeditSegment {
                    text: "ng".to_owned(),
                    kind: PreeditKind::Corrected,
                },
            ],
            cursor: 2,
            ..Frame::default()
        };
        let layout = resources.layout(screen, &frame, false);
        unsafe {
            let _ = ReleaseDC(None, screen);
        }
        let preedit = layout.preedit.as_ref().expect("拼音行");
        assert_eq!(preedit.pieces.len(), 3);
        assert_eq!(preedit.pieces[0].style, PreeditStyle::Typed);
        assert_eq!(preedit.pieces[1].style, PreeditStyle::Rest);
        assert_eq!(preedit.pieces[2].style, PreeditStyle::Struck);
        // 光标落在第 2 个字符之后：正好是第一段与第二段的分界。
        let caret = preedit.caret.expect("光标");
        assert!(caret.left > preedit.pieces[0].rect.left);
        assert_eq!(caret.left, preedit.pieces[1].rect.left);
        assert_eq!(
            caret.bottom - caret.top,
            resources.pinyin_height,
            "光标与拼音行一样高"
        );
    }

    /// 翻译 Tip 按段画：词性斜体、释义按学没学会取色，放不下时逐段截断。
    #[test]
    fn the_tip_is_split_into_italic_pos_and_colored_senses() {
        let resources = Resources::new(&CandidateStyle::default(), 96);
        let screen = unsafe { GetDC(None) };
        if screen.is_invalid() {
            return;
        }
        let tip = Tip {
            word: "悲伤的".to_owned(),
            learned: false,
            senses: vec![
                Sense {
                    pos: Some("adj.".to_owned()),
                    text: "sad".to_owned(),
                    reading: None,
                },
                Sense {
                    pos: Some("n.".to_owned()),
                    text: "sorrow".to_owned(),
                    reading: Some("sorrow".to_owned()),
                },
            ],
        };
        let frame = Frame {
            candidates: cloudime_core::CandidateList {
                items: vec![candidate("悲伤的")],
            },
            tip: Some(tip),
            ..Frame::default()
        };
        let layout = resources.layout(screen, &frame, false);
        unsafe {
            let _ = ReleaseDC(None, screen);
        }
        let tones: Vec<TipTone> = layout.tip.iter().map(|piece| piece.tone).collect();
        assert_eq!(
            tones,
            vec![
                TipTone::Meta,
                TipTone::Fresh,
                TipTone::Meta,
                TipTone::Meta,
                TipTone::Fresh,
                TipTone::Meta
            ],
            "词性 / 分号 / 读音括号用 Meta，释义按新鲜度上色"
        );
        assert!(layout.tip[0].italic, "词性斜体");
        assert!(!layout.tip[1].italic, "释义不斜体");
        let texts: Vec<String> = layout
            .tip
            .iter()
            .map(|piece| String::from_utf16(&piece.text).unwrap_or_default())
            .collect();
        assert_eq!(texts[0], "adj. ");
        assert_eq!(texts[5], "(sorrow)");
    }

    /// 以词定字模式：`tip_label` 用候选项文本色画在 Tip 位置，两行提示放得下（窗口加宽）。
    #[test]
    fn tip_label_and_hints_fit_the_window() {
        let resources = Resources::new(
            &CandidateStyle {
                min_width: 40.0,
                ..CandidateStyle::default()
            },
            96,
        );
        let screen = unsafe { GetDC(None) };
        if screen.is_invalid() {
            return;
        }
        let plain = Frame {
            candidates: cloudime_core::CandidateList {
                items: vec![candidate("云")],
            },
            ..Frame::default()
        };
        let mut frame = plain.clone();
        frame.tip_label = Some("以词定字模式".to_owned());
        frame.hints = vec![
            "按Ctrl+主键盘/关闭".to_owned(),
            "按Escape退出输入".to_owned(),
        ];
        let plain_layout = resources.layout(screen, &plain, false);
        let layout = resources.layout(screen, &frame, false);
        unsafe {
            let _ = ReleaseDC(None, screen);
        }
        assert_eq!(layout.tip.len(), 1);
        assert_eq!(layout.tip[0].tone, TipTone::Text);
        assert_eq!(
            String::from_utf16_lossy(&layout.tip[0].text),
            "以词定字模式"
        );
        let hints: Vec<String> = layout
            .hints
            .iter()
            .map(|hint| String::from_utf16_lossy(&hint.text.text))
            .collect();
        assert_eq!(hints, ["按Ctrl+主键盘/关闭", "按Escape退出输入"]);
        assert!(layout.width > plain_layout.width, "提示整句应把窗口加宽");
    }

    /// 在线翻译里写 `\n` 就分多行，窗口跟着变高。
    #[test]
    fn online_translation_newlines_make_more_lines() {
        let resources = Resources::new(&CandidateStyle::default(), 96);
        let screen = unsafe { GetDC(None) };
        if screen.is_invalid() {
            return;
        }
        let mut frame = Frame {
            candidates: cloudime_core::CandidateList {
                items: vec![candidate("云")],
            },
            online: Some(cloudime_platform::protocol::OnlineLine {
                text: "一行".to_owned(),
                state: cloudime_platform::protocol::OnlineState::Done,
            }),
            ..Frame::default()
        };
        let one = resources.layout(screen, &frame, false);
        frame.online = Some(cloudime_platform::protocol::OnlineLine {
            text: "一行\n二行".to_owned(),
            state: cloudime_platform::protocol::OnlineState::Done,
        });
        let two = resources.layout(screen, &frame, false);
        unsafe {
            let _ = ReleaseDC(None, screen);
        }
        let one = one.online.expect("在线翻译");
        let two = two.online.expect("在线翻译");
        assert_eq!(one.lines.len(), 1);
        assert_eq!(two.lines.len(), 2);
        assert!(two.prefix.is_some(), "前缀只画在第一行");
        let first: String = String::from_utf16(&two.lines[0].text).unwrap_or_default();
        let second: String = String::from_utf16(&two.lines[1].text).unwrap_or_default();
        assert_eq!(first, "一行");
        assert_eq!(second, "二行");
        assert!(
            two.lines[1].rect.left < two.lines[0].rect.left,
            "第二行从最左边起笔"
        );
    }

    /// 辅助码两头补 `[` `]`，已经敲上的那几位量出宽度（画下划线用）。
    #[test]
    fn the_auxiliary_is_bracketed_and_tracks_the_typed_prefix() {
        let resources = Resources::new(&CandidateStyle::default(), 96);
        let screen = unsafe { GetDC(None) };
        if screen.is_invalid() {
            return;
        }
        let mut item = candidate("云");
        item.auxiliary = Some("XH".to_owned());
        item.auxiliary_typed = Some("X".to_owned());
        let frame = Frame {
            candidates: cloudime_core::CandidateList { items: vec![item] },
            ..Frame::default()
        };
        let layout = resources.layout(screen, &frame, false);
        let auxiliary = layout.cells[0].auxiliary.as_ref().expect("辅助码");
        let full_width = resources.index_width(screen, &auxiliary.text);
        unsafe {
            let _ = ReleaseDC(None, screen);
        }
        assert_eq!(
            String::from_utf16(&auxiliary.text).unwrap_or_default(),
            "[XH]"
        );
        assert!(auxiliary.typed_width > 0, "已敲的那一位要有下划线宽度");
        assert!(auxiliary.typed_width < full_width, "下划线只覆盖已敲部分");
    }

    /// u 模式符号窗口：右侧键位映射面板要在同一个窗口里加宽，且高亮条仍只铺左侧候选列。
    #[test]
    fn symbol_panel_is_merged_into_the_same_window() {
        let resources = Resources::new(&CandidateStyle::default(), 96);
        let screen = unsafe { GetDC(None) };
        if screen.is_invalid() {
            return;
        }
        let cap = |key: &str, mapping: &str| KeyCap {
            key: key.to_owned(),
            initial: String::new(),
            mapping: mapping.to_owned(),
            shifted: "!".to_owned(),
        };
        let rows = (0..4)
            .map(|_| {
                (0..12)
                    .map(|column| cap("Q", if column % 2 == 0 { "，" } else { "。" }))
                    .collect()
            })
            .collect();
        let mut frame = Frame {
            candidates: cloudime_core::CandidateList {
                items: vec![candidate("常用符号"), candidate("希腊字母")],
            },
            ..Frame::default()
        };
        let plain = resources.layout(screen, &frame, false);
        frame.symbol_aux = Some(KeyMapLayout {
            rows,
            footer: Some("按下Tab切换\n平假名/片假名".to_owned()),
            symbol: true,
            ..KeyMapLayout::default()
        });
        let merged = resources.layout(screen, &frame, false);
        let highlight = resources.highlight_rect(&merged, &frame);
        unsafe {
            let _ = ReleaseDC(None, screen);
        }
        assert!(merged.symbol_aux.is_some());
        assert!(
            merged.width > plain.width + 200,
            "键位映射面板应把窗口加宽：{} → {}",
            plain.width,
            merged.width
        );
        assert!(merged.height >= plain.height);
        let panel = merged.symbol_aux.as_ref().expect("面板");
        let highlight = highlight.expect("高亮条");
        assert_eq!(highlight.left, 4, "高亮条离窗口左沿 4 物理像素");
        assert_eq!(
            panel.separator.left - highlight.right,
            4,
            "高亮条离分隔线也是 4 物理像素"
        );
        assert_eq!(
            (panel.separator.top, panel.separator.bottom),
            (0, merged.height),
            "分隔线要画到窗口两端"
        );
        assert!(!panel.footer.is_empty(), "分类提示要画在 Z 键左边");
        assert!(panel.footer.len() <= 3, "提示最多换 3 行");
        assert!(
            panel.footer[0].rect.right <= panel.cells[36].rect.left,
            "提示要放在最后一排左边的空白里"
        );
        let z = &panel.cells[36];
        let block = panel.footer.len() as i32 * resources.key_map_footer_height;
        let expected = z.rect.top + ((z.rect.bottom - z.rect.top) - block).max(0) / 2;
        assert_eq!(
            panel.footer[0].rect.top, expected,
            "提示要以 Z 键为基准垂直居中"
        );
    }

    /// 额外按键提示放不下时窗口要加宽，而不是把整句提示截断。
    #[test]
    fn hints_widen_the_window_instead_of_truncating() {
        let resources = Resources::new(
            &CandidateStyle {
                min_width: 60.0,
                ..CandidateStyle::default()
            },
            96,
        );
        let screen = unsafe { GetDC(None) };
        if screen.is_invalid() {
            return;
        }
        let mut frame = Frame {
            candidates: cloudime_core::CandidateList {
                items: vec![candidate("u")],
            },
            ..Frame::default()
        };
        let plain = resources.layout(screen, &frame, false);
        frame.hints = vec![
            "按空格进入快速符号输入".to_owned(),
            "按Tab打开特殊字符输入器".to_owned(),
        ];
        let wide = resources.layout(screen, &frame, false);
        unsafe {
            let _ = ReleaseDC(None, screen);
        }
        assert!(wide.width > plain.width, "提示整句应把窗口加宽");
        let texts: Vec<String> = wide
            .hints
            .iter()
            .map(|hint| String::from_utf16(&hint.text.text).unwrap_or_default())
            .collect();
        assert_eq!(
            texts,
            vec![
                "按空格进入快速符号输入".to_owned(),
                "按Tab打开特殊字符输入器".to_owned()
            ],
            "提示整句都要显示"
        );
    }

    /// 额外内容的角标（云输入候选的「云」/「☁️」）：排在正文右边，窗口把角标宽度也算进去。
    #[test]
    fn hint_badges_follow_the_extra_text() {
        let resources = Resources::new(
            &CandidateStyle {
                min_width: 60.0,
                ..CandidateStyle::default()
            },
            96,
        );
        let screen = unsafe { GetDC(None) };
        if screen.is_invalid() {
            return;
        }
        let mut frame = Frame {
            candidates: cloudime_core::CandidateList {
                items: vec![candidate("云")],
            },
            hints: vec!["云候选".to_owned()],
            ..Frame::default()
        };
        let plain = resources.layout(screen, &frame, false);
        frame.hint_badges = vec![Some("☁️".to_owned())];
        let badged = resources.layout(screen, &frame, false);
        unsafe {
            let _ = ReleaseDC(None, screen);
        }
        let line = &badged.hints[0];
        assert_eq!(String::from_utf16_lossy(&line.text.text), "云候选");
        let badge = line.badge.as_ref().expect("角标");
        assert_eq!(String::from_utf16_lossy(&badge.text), "☁️");
        assert!(
            badge.rect.left > line.text.rect.left && badge.rect.right > badge.rect.left,
            "角标排在正文右侧"
        );
        assert!(
            badged.width >= plain.width,
            "角标不会把窗口挤窄：{} -> {}",
            plain.width,
            badged.width
        );
    }

    /// 说明面板并进主窗口右侧：窗口加宽，标题 / 正文 / 退出提示都在面板里，分隔线在左。
    #[test]
    fn v_mode_help_is_merged_into_the_right_side() {
        let resources = Resources::new(&CandidateStyle::default(), 96);
        let screen = unsafe { GetDC(None) };
        if screen.is_invalid() {
            return;
        }
        let mut frame = Frame {
            candidates: cloudime_core::CandidateList {
                items: vec![candidate("v")],
            },
            ..Frame::default()
        };
        let plain = resources.layout(screen, &frame, false);
        frame.v_help = Some(cloudime_platform::protocol::VHelp {
            title: "V模式".to_owned(),
            paragraphs: vec![
                "输入数学表达式进行计算，支持数学函数（例如“sin(30)+lg(100)”）。".to_owned(),
                "输入 sj/rq/xq/xz 获得时间/日期/星期/现在（例如“xz”）。".to_owned(),
            ],
            footer: Some("按Tab/Esc退出".to_owned()),
        });
        let merged = resources.layout(screen, &frame, false);
        let panel = merged.v_help.as_ref().expect("说明面板");
        let highlight = resources.highlight_rect(&merged, &frame).expect("高亮条");
        let widest = panel
            .body
            .iter()
            .map(|line| resources.text_width(screen, resources.tip_font, &line.text))
            .max()
            .unwrap_or(0);
        unsafe {
            let _ = ReleaseDC(None, screen);
        }
        assert!(
            merged.width > plain.width + 200,
            "说明面板应把窗口加宽：{} → {}",
            plain.width,
            merged.width
        );
        assert!(merged.height >= plain.height);
        assert_eq!(
            String::from_utf16(&panel.title.text).unwrap_or_default(),
            "V模式"
        );
        assert!(!panel.body.is_empty(), "正文至少一行");
        assert!(!panel.footer.is_empty(), "退出提示要画");
        assert!(
            panel.separator.right <= panel.title.rect.left,
            "分隔线要在面板左侧"
        );
        assert!(
            widest <= resources.help_text_width,
            "正文要折进面板宽度里：{widest} > {}",
            resources.help_text_width
        );
        assert_eq!(highlight.left, 4, "高亮条离窗口左沿 4 物理像素");
        assert_eq!(
            panel.separator.left - highlight.right,
            4,
            "高亮条离分隔线也是 4 物理像素"
        );
        assert_eq!(
            (panel.separator.top, panel.separator.bottom),
            (0, merged.height),
            "分隔线要画到窗口两端"
        );
    }
}
