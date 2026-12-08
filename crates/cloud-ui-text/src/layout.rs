//! 文本布局：断行、光标 / 选区矩形与点击命中。
//!
//! 这一层只做几何，不画任何东西。`View` 用返回的行位置输出文字，再用 `caret` /
//! `selection` 画光标和选区。

use unicode_segmentation::UnicodeSegmentation;

use crate::{Cursor, Editor, MASK, ShapedGlyph, ShapedLine, ShapedText};

/// 布局参数。
#[derive(Debug, Clone, Copy)]
pub struct LayoutStyle {
    /// 内容可用宽度（点）。
    pub width: f32,
    /// 是否自动换行；单行编辑框传 `false`。
    pub wrap: bool,
    /// 行高（点）。
    pub line_height: f32,
    /// 行与行之间的额外间距（点）；单行忽略。
    pub line_gap: f32,
}

/// 一行文字在显示文本里的范围。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Line {
    pub start: usize,
    pub end: usize,
    pub y: f32,
    pub width: f32,
    /// 段落方向是否为 RTL。
    pub rtl: bool,
}

/// 光标矩形（相对编辑框内容左上角）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Caret {
    pub x: f32,
    pub y: f32,
    pub height: f32,
    /// 光标所在行，便于滚动。
    pub line: usize,
}

/// 一行的可点击边界（显示文本 byte 位置 + x）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextStop {
    pub pos: usize,
    pub x: f32,
}

/// 矩形（相对编辑框内容左上角）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayoutRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// 一次布局结果。
#[derive(Debug, Clone, PartialEq)]
pub struct TextLayout {
    pub lines: Vec<Line>,
    /// 每行的边界；`stops[line]` 从行首到行尾。
    ///
    /// 连字 / 上下文替换下，一个字形簇可以覆盖多个 grapheme；
    /// stop 仍按 grapheme 给出，x 在簇内按宽度均分。
    pub stops: Vec<Vec<TextStop>>,
    /// 每行的字形簇边界（字节位置）；绘制时只能在簇边界切分。
    pub clusters: Vec<Vec<usize>>,
    pub caret: Caret,
    pub selection: Vec<LayoutRect>,
    pub content_width: f32,
    pub content_height: f32,
}

/// 按宽度与换行设置排版 `editor`；`measure` 返回一段显示文本的像素宽度。
///
/// 这是逐 grapheme 的兼容路径；需要连字 / cluster 时用 [`layout_shaped`]。
pub fn layout(
    editor: &Editor,
    style: LayoutStyle,
    mut measure: impl FnMut(&str) -> f32,
) -> TextLayout {
    layout_shaped(editor, style, |text, style| {
        grapheme_shape(text, style, &mut measure)
    })
}

/// 用整形结果排版 `editor`。
///
/// `shape` 负责行内整形（可以含连字 / 上下文替换），返回每行的字形簇；
/// 本函数只算光标、选区、点击命中所需要的几何。
pub fn layout_shaped(
    editor: &Editor,
    style: LayoutStyle,
    mut shape: impl FnMut(&str, &LayoutStyle) -> ShapedText,
) -> TextLayout {
    let display = editor.display_text();
    let text = display.as_ref();
    let line_height = style.line_height.max(1.0);
    let mut shaped = shape(text, &style);
    if shaped.lines.is_empty() {
        shaped.lines.push(ShapedLine {
            start: 0,
            end: 0,
            y: 0.0,
            width: 0.0,
            rtl: false,
            glyphs: Vec::new(),
        });
    }

    let mut lines = Vec::with_capacity(shaped.lines.len());
    let mut stops = Vec::with_capacity(shaped.lines.len());
    let mut clusters = Vec::with_capacity(shaped.lines.len());
    for line in &shaped.lines {
        let start = line.start.min(text.len());
        let end = line.end.min(text.len()).max(start);
        let line_width = line.width.max(0.0);
        lines.push(Line {
            start,
            end,
            y: line.y,
            width: line_width,
            rtl: line.rtl,
        });
        let (row, bounds) = build_stops(text, start, end, line, line_width);
        stops.push(row);
        clusters.push(bounds);
    }

    let caret_pos = display_position(editor, editor.cursor().caret);
    let caret_line = lines
        .iter()
        .rposition(|line| line.start <= caret_pos)
        .unwrap_or(0);
    let line = lines[caret_line];
    let caret_x = x_at(&stops[caret_line], caret_pos.clamp(line.start, line.end));
    let caret = Caret {
        x: caret_x,
        y: line.y,
        height: line_height,
        line: caret_line,
    };

    let range = display_range(editor, editor.cursor());
    let mut selection = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let raw_start = range.start.max(line.start).min(line.end);
        let raw_end = range.end.min(line.end).max(raw_start);
        if raw_end <= raw_start {
            continue;
        }
        // 按字形簇与选区的交集生成视觉矩形；RTL / 混合 bidi 可能得到多段。
        let mut intervals: Vec<(f32, f32)> = Vec::new();
        for glyph in &shaped.lines[index].glyphs {
            let start = glyph.start.max(line.start).min(line.end);
            let end = glyph.end.max(start).min(line.end);
            if start < raw_end && end > raw_start {
                intervals.push((glyph.x, glyph.x + glyph.width));
            }
        }
        intervals.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut merged: Vec<(f32, f32)> = Vec::new();
        for (left, right) in intervals {
            if let Some(last) = merged.last_mut()
                && left <= last.1 + 0.5
            {
                last.1 = last.1.max(right);
                continue;
            }
            merged.push((left, right));
        }
        for (left, right) in merged {
            selection.push(LayoutRect {
                x: left,
                y: line.y,
                width: (right - left).max(0.0),
                height: line_height,
            });
        }
    }

    let content_width = lines.iter().map(|line| line.width).fold(0.0, f32::max);
    // 行间距已包含在 shaper 给出的 y 里；最后一行后面不再多留。
    let content_height = lines
        .last()
        .map_or(line_height, |line| line.y + line_height)
        .max(line_height);
    TextLayout {
        lines,
        stops,
        clusters,
        caret,
        selection,
        content_width,
        content_height,
    }
}

/// 兼容路径：按 grapheme 切成一行行，每个 grapheme 一个字形簇。
pub fn grapheme_shape(
    text: &str,
    style: &LayoutStyle,
    measure: &mut impl FnMut(&str) -> f32,
) -> ShapedText {
    let line_height = style.line_height.max(1.0);
    let line_gap = style.line_gap.max(0.0);
    let line_step = line_height + line_gap;
    let width = style.width.max(1.0);
    let mut lines = Vec::new();
    let mut line_start = 0;
    let mut line_y = 0.0;
    let mut line_width = 0.0;
    let mut last_break: Option<(usize, f32)> = None;

    fn push_line(
        lines: &mut Vec<ShapedLine>,
        text: &str,
        start: usize,
        end: usize,
        y: f32,
        measure: &mut impl FnMut(&str) -> f32,
    ) {
        let mut glyphs = Vec::new();
        let mut x = 0.0;
        for (offset, grapheme) in text[start..end].grapheme_indices(true) {
            let glyph_start = start + offset;
            let glyph_end = glyph_start + grapheme.len();
            let next_x = measure(&text[start..glyph_end]);
            glyphs.push(ShapedGlyph {
                start: glyph_start,
                end: glyph_end,
                x,
                width: (next_x - x).max(0.0),
                rtl: false,
            });
            x = next_x;
        }
        lines.push(ShapedLine {
            start,
            end,
            y,
            width: measure(&text[start..end]),
            rtl: false,
            glyphs,
        });
    }

    for (index, grapheme) in text.grapheme_indices(true) {
        if grapheme == "\n" {
            push_line(&mut lines, text, line_start, index, line_y, measure);
            line_y += line_step;
            line_start = index + grapheme.len();
            line_width = 0.0;
            last_break = None;
            continue;
        }
        let grapheme_width = measure(grapheme);
        if style.wrap && line_width + grapheme_width > width && index > line_start {
            let (break_at, _) = last_break
                .filter(|(at, _)| *at > line_start)
                .unwrap_or((index, line_width));
            push_line(&mut lines, text, line_start, break_at, line_y, measure);
            line_y += line_step;
            line_start = break_at;
            line_width = measure(&text[line_start..index]);
            last_break = None;
        }
        line_width += grapheme_width;
        if grapheme == " " {
            last_break = Some((index + grapheme.len(), line_width));
        }
    }
    push_line(&mut lines, text, line_start, text.len(), line_y, measure);
    ShapedText { lines }
}

/// 把一行的字形簇展开成逐 grapheme 的 stop，并收集簇边界。
fn build_stops(
    text: &str,
    line_start: usize,
    line_end: usize,
    line: &ShapedLine,
    line_width: f32,
) -> (Vec<TextStop>, Vec<usize>) {
    // 视觉顺序可能是 RTL，按逻辑起点排序后再生成 stop。
    let mut ordered: Vec<&ShapedGlyph> = line.glyphs.iter().collect();
    ordered.sort_by_key(|glyph| glyph.start);

    let mut row = Vec::new();
    let mut clusters = vec![line_start];
    for glyph in ordered {
        let start = glyph.start.max(line_start).min(line_end);
        let end = glyph.end.max(start).min(line_end);
        if start >= end {
            continue;
        }
        let start_x = if glyph.rtl {
            glyph.x + glyph.width
        } else {
            glyph.x
        };
        if row.is_empty() {
            row.push(TextStop {
                pos: line_start,
                x: start_x,
            });
        } else if start > last_pos(&row) {
            row.push(TextStop {
                pos: start,
                x: start_x,
            });
        }

        let cluster = &text[start..end];
        let total = cluster.graphemes(true).count().max(1);
        let step = glyph.width / total as f32;
        for (index, (offset, grapheme)) in cluster.grapheme_indices(true).enumerate() {
            let pos = start + offset + grapheme.len();
            if pos > last_pos(&row) {
                let step_x = step * (index as f32 + 1.0);
                row.push(TextStop {
                    pos,
                    x: if glyph.rtl {
                        glyph.x + glyph.width - step_x
                    } else {
                        glyph.x + step_x
                    },
                });
            }
        }
        if end > *clusters.last().unwrap_or(&line_start) {
            clusters.push(end);
        }
    }

    if row.is_empty() {
        row.push(TextStop {
            pos: line_start,
            x: 0.0,
        });
    }
    let last = last_pos(&row);
    if last < line_end {
        let end_x = if line.rtl { 0.0 } else { line_width };
        row.push(TextStop {
            pos: line_end,
            x: end_x,
        });
        clusters.push(line_end);
    } else if last == line_end && !line.rtl {
        // LTR 行尾可能还有 tracking，按整行宽度收口。
        if let Some(stop) = row.last_mut() {
            stop.x = stop.x.max(line_width);
        }
    }
    (row, clusters)
}

fn last_pos(row: &[TextStop]) -> usize {
    row.last().map_or(0, |stop| stop.pos)
}

fn cluster_floor(bounds: &[usize], pos: usize) -> usize {
    bounds
        .iter()
        .copied()
        .take_while(|bound| *bound <= pos)
        .last()
        .unwrap_or(pos)
}

fn cluster_ceil(bounds: &[usize], pos: usize) -> usize {
    bounds
        .iter()
        .copied()
        .find(|bound| *bound >= pos)
        .unwrap_or(pos)
}

/// 某个字节位置的 x；位置落在 grapheme 中间时取前一个 stop。
fn x_at(row: &[TextStop], pos: usize) -> f32 {
    let mut previous = row.first().copied().unwrap_or(TextStop { pos, x: 0.0 });
    for stop in row {
        if stop.pos == pos {
            return stop.x;
        }
        if stop.pos > pos {
            return previous.x;
        }
        previous = *stop;
    }
    previous.x
}

impl TextLayout {
    /// 显示文本里任意位置（byte）的插入光标矩形；越界时夹到首 / 尾。
    pub fn caret_rect_at(&self, pos: usize) -> Option<LayoutRect> {
        let end = self.lines.last()?.end;
        let pos = pos.min(end);
        let index = self
            .lines
            .iter()
            .rposition(|line| line.start <= pos)
            .unwrap_or(0);
        let line = self.lines[index];
        let x = self.stops[index]
            .iter()
            .rev()
            .find(|stop| stop.pos <= pos)
            .map_or(0.0, |stop| stop.x);
        Some(LayoutRect {
            x,
            y: line.y,
            width: 1.0,
            height: self.caret.height,
        })
    }

    /// 把内容坐标 `(x, y)` 换成编辑器光标；超出编辑框时夹到首 / 尾。
    pub fn hit_test(&self, editor: &Editor, x: f32, y: f32) -> Cursor {
        // 有行间距时，两行 y 之差就是实际行步长。
        let step = self.line_step();
        let index = ((y / step).floor().max(0.0) as usize).min(self.lines.len() - 1);
        self.cursor_at_line_x(editor, index, x, false)
    }

    /// 行步长（行高 + 行间距）；只有一行时按行高。
    pub fn line_step(&self) -> f32 {
        self.lines
            .get(1)
            .map(|line| line.y - self.lines[0].y)
            .filter(|step| *step > 0.0)
            .unwrap_or_else(|| self.caret.height.max(1.0))
    }

    /// 当前光标所在行。
    pub fn caret_line(&self) -> usize {
        self.caret.line.min(self.lines.len().saturating_sub(1))
    }

    /// 某一行是否按 RTL 排版。
    pub fn line_is_rtl(&self, line: usize) -> bool {
        self.lines.get(line).is_some_and(|line| line.rtl)
    }

    /// 行内不超过 `pos` 的最近字形簇边界。
    pub fn cluster_floor(&self, line: usize, pos: usize) -> usize {
        let bounds = self.clusters.get(line).map_or(&[][..], Vec::as_slice);
        cluster_floor(bounds, pos)
    }

    /// 行内不小于 `pos` 的最近字形簇边界。
    pub fn cluster_ceil(&self, line: usize, pos: usize) -> usize {
        let bounds = self.clusters.get(line).map_or(&[][..], Vec::as_slice);
        cluster_ceil(bounds, pos)
    }

    /// 当前视觉行的行首 / 行尾（自动换行后的行，不只是 `\n`）。
    pub fn line_home_cursor(&self, editor: &Editor, extend: bool) -> Cursor {
        let index = self.caret_line();
        let pos = original_position(editor, self.lines[index].start);
        self.make_cursor(editor, pos, extend)
    }

    /// 当前视觉行的行尾。
    pub fn line_end_cursor(&self, editor: &Editor, extend: bool) -> Cursor {
        let index = self.caret_line();
        let pos = original_position(editor, self.lines[index].end);
        self.make_cursor(editor, pos, extend)
    }

    /// 上 / 下移到目标视觉行，`x` 是保留的列位置。
    pub fn vertical_cursor(
        &self,
        editor: &Editor,
        target_line: usize,
        x: f32,
        extend: bool,
    ) -> Cursor {
        self.cursor_at_line_x(editor, target_line, x, extend)
    }

    fn cursor_at_line_x(&self, editor: &Editor, index: usize, x: f32, extend: bool) -> Cursor {
        let index = index.min(self.lines.len().saturating_sub(1));
        let line = self.lines[index];
        // 按视觉 x 排序：RTL 行的逻辑位置从左到右是递减的。
        let mut visual = self.stops[index].clone();
        visual.sort_by(|a, b| a.x.total_cmp(&b.x));
        let local = x.max(0.0);
        let first = visual.first().copied().unwrap_or(TextStop {
            pos: line.start,
            x: 0.0,
        });
        let mut previous_x = first.x;
        let mut previous_pos = first.pos;
        let mut pos = visual.last().map_or(line.end, |stop| stop.pos);
        for stop in &visual {
            if local <= stop.x {
                pos = if local - previous_x < stop.x - local {
                    previous_pos
                } else {
                    stop.pos
                };
                break;
            }
            previous_x = stop.x;
            previous_pos = stop.pos;
        }
        let pos = original_position(editor, pos);
        self.make_cursor(editor, pos, extend)
    }

    fn make_cursor(&self, editor: &Editor, pos: usize, extend: bool) -> Cursor {
        if extend {
            Cursor::span(editor.cursor().anchor, pos)
        } else {
            Cursor::at(pos)
        }
    }
}

fn display_position(editor: &Editor, pos: usize) -> usize {
    if editor.is_password() {
        editor.text()[..pos].graphemes(true).count() * MASK.len()
    } else {
        pos
    }
}

fn display_range(editor: &Editor, cursor: Cursor) -> std::ops::Range<usize> {
    let range = cursor.selection();
    display_position(editor, range.start)..display_position(editor, range.end)
}

fn original_position(editor: &Editor, display: usize) -> usize {
    if !editor.is_password() {
        return display;
    }
    let count = editor.text().graphemes(true).count();
    let index = (display / MASK.len()).min(count);
    editor
        .text()
        .grapheme_indices(true)
        .nth(index)
        .map_or(editor.text().len(), |(at, _)| at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TextType;

    fn measure(text: &str) -> f32 {
        text.graphemes(true).count() as f32 * 10.0
    }

    fn style(width: f32, wrap: bool) -> LayoutStyle {
        LayoutStyle {
            width,
            wrap,
            line_height: 20.0,
            line_gap: 0.0,
        }
    }

    /// 行间距只加在行之间：行步长 = 行高 + 间距，光标高度仍是行高。
    #[test]
    fn ligature_cluster_subdivides_caret_hit_and_selection() {
        let shaped = ShapedText {
            lines: vec![ShapedLine {
                start: 0,
                end: 2,
                y: 0.0,
                width: 20.0,
                rtl: false,
                glyphs: vec![ShapedGlyph {
                    start: 0,
                    end: 2,
                    x: 0.0,
                    width: 20.0,
                    rtl: false,
                }],
            }],
        };
        let mut editor = Editor::new("->");
        let layout = layout_shaped(&editor, style(100.0, false), |_, _| shaped.clone());
        assert_eq!(layout.clusters[0], vec![0, 2]);
        assert!((layout.caret_rect_at(1).expect("caret").x - 10.0).abs() < 0.01);
        assert_eq!(layout.hit_test(&editor, 15.0, 0.0).caret, 2);

        editor.set_cursor(Cursor::span(0, 1));
        let layout = layout_shaped(&editor, style(100.0, false), |_, _| shaped.clone());
        assert!(
            (layout.selection[0].width - 20.0).abs() < 0.01,
            "选区对齐到字形簇边界"
        );
        assert_eq!(layout.cluster_floor(0, 1), 0);
        assert_eq!(layout.cluster_ceil(0, 1), 2);
    }

    #[test]
    fn rtl_cluster_places_caret_and_hit_test_visually() {
        let shaped = ShapedText {
            lines: vec![ShapedLine {
                start: 0,
                end: 2,
                y: 0.0,
                width: 20.0,
                rtl: true,
                glyphs: vec![ShapedGlyph {
                    start: 0,
                    end: 2,
                    x: 0.0,
                    width: 20.0,
                    rtl: true,
                }],
            }],
        };
        let editor = Editor::new("ab");
        let layout = layout_shaped(&editor, style(100.0, false), |_, _| shaped.clone());
        assert!(layout.line_is_rtl(0));
        // RTL 逻辑起点在右侧；逻辑第 1 个 grapheme 之后在中间。
        assert!((layout.caret_rect_at(1).expect("caret").x - 10.0).abs() < 0.01);
        assert!(layout.caret_rect_at(2).expect("caret").x.abs() < 0.01);
        assert_eq!(layout.hit_test(&editor, 18.0, 0.0).caret, 0);
        assert_eq!(layout.hit_test(&editor, 2.0, 0.0).caret, 2);

        let mut editor = Editor::new("ab");
        editor.set_cursor(Cursor::span(0, 1));
        let layout = layout_shaped(&editor, style(100.0, false), |_, _| shaped.clone());
        assert!(layout.selection[0].width > 0.0, "RTL 选区宽度不能为负");
    }

    #[test]
    fn mixed_bidi_selection_can_produce_multiple_rects() {
        let shaped = ShapedText {
            lines: vec![ShapedLine {
                start: 0,
                end: 2,
                y: 0.0,
                width: 30.0,
                rtl: false,
                glyphs: vec![
                    ShapedGlyph {
                        start: 0,
                        end: 1,
                        x: 0.0,
                        width: 10.0,
                        rtl: false,
                    },
                    ShapedGlyph {
                        start: 1,
                        end: 2,
                        x: 20.0,
                        width: 10.0,
                        rtl: true,
                    },
                ],
            }],
        };
        let mut editor = Editor::new("ab");
        editor.set_cursor(Cursor::span(0, 2));
        let layout = layout_shaped(&editor, style(100.0, false), |_, _| shaped.clone());
        assert_eq!(layout.selection.len(), 2, "两段视觉不连续的选区");
    }

    #[test]
    fn line_gap_adds_space_between_lines_and_hit_test_follows_it() {
        let editor = Editor::new("abcdef");
        let layout = layout(
            &editor,
            LayoutStyle {
                width: 35.0,
                wrap: true,
                line_height: 20.0,
                line_gap: 6.0,
            },
            measure,
        );
        assert_eq!(layout.lines[1].y, 26.0);
        assert_eq!(layout.caret.height, 20.0);
        assert_eq!(layout.content_height, 46.0);
        // 第二行（y 26..46）里 x=10 落在第 4 个字符前。
        assert_eq!(layout.hit_test(&editor, 10.0, 40.0).caret, 4);
    }

    #[test]
    fn single_line_caret_sits_at_the_end() {
        let editor = Editor::new("abc");
        let layout = layout(&editor, style(100.0, false), measure);
        assert_eq!(layout.lines.len(), 1);
        assert_eq!(
            layout.caret,
            Caret {
                x: 30.0,
                y: 0.0,
                height: 20.0,
                line: 0
            }
        );
        assert_eq!(layout.content_height, 20.0);
    }

    #[test]
    fn caret_rect_at_maps_any_offset_to_its_line() {
        let editor = Editor::new("abcdef");
        let layout = layout(&editor, style(35.0, true), measure);
        // 第一行 0..3、第二行 3..6，每 10 点一个字符。
        let start = layout.caret_rect_at(0).expect("line 0");
        assert_eq!((start.x, start.y), (0.0, 0.0));
        let middle = layout.caret_rect_at(4).expect("line 1");
        assert_eq!((middle.x, middle.y), (10.0, 20.0));
        let end = layout.caret_rect_at(99).expect("clamped to end");
        assert_eq!((end.x, end.y), (30.0, 20.0));
    }

    #[test]
    fn wraps_when_the_line_is_full() {
        let editor = Editor::new("abcdef");
        let layout = layout(&editor, style(35.0, true), measure);
        assert_eq!(layout.lines.len(), 2);
        assert_eq!((layout.lines[0].start, layout.lines[0].end), (0, 3));
        assert_eq!((layout.lines[1].start, layout.lines[1].end), (3, 6));
        assert_eq!(layout.caret.x, 30.0);
        assert_eq!(layout.caret.y, 20.0);
        assert_eq!(layout.content_height, 40.0);
    }

    #[test]
    fn vertical_and_line_navigation_follow_wrapped_lines() {
        let mut editor = Editor::new("abcdef");
        editor.set_cursor(Cursor::at(4));
        let text_layout = layout(&editor, style(35.0, true), measure);
        // 第 0 行 0..3、第 1 行 3..6；列位置 10 点 = 一个字符。
        let up = text_layout.vertical_cursor(&editor, 0, 10.0, false);
        assert_eq!(up.caret, 1);
        let down = text_layout.vertical_cursor(&editor, 1, 10.0, false);
        assert_eq!(down.caret, 4);

        assert_eq!(text_layout.line_home_cursor(&editor, false).caret, 3);
        assert_eq!(text_layout.line_end_cursor(&editor, false).caret, 6);

        // Shift 保留原锚点。
        editor.set_cursor(Cursor::span(0, 4));
        let text_layout = layout(&editor, style(35.0, true), measure);
        let extended = text_layout.vertical_cursor(&editor, 0, 10.0, true);
        assert_eq!(extended.anchor, 0);
        assert_eq!(extended.caret, 1);
    }

    #[test]
    fn explicit_newlines_start_new_lines() {
        let editor = Editor::new("ab\ncd");
        let layout = layout(&editor, style(100.0, true), measure);
        assert_eq!(layout.lines.len(), 2);
        assert_eq!(layout.caret.x, 20.0);
        assert_eq!(layout.caret.y, 20.0);
    }

    #[test]
    fn selection_becomes_line_rects() {
        let mut editor = Editor::new("abcdef");
        editor.set_cursor(Cursor::span(1, 5));
        let layout = layout(&editor, style(100.0, false), measure);
        assert_eq!(layout.selection.len(), 1);
        assert_eq!(layout.selection[0].x, 10.0);
        assert_eq!(layout.selection[0].width, 40.0);
        assert_eq!(layout.selection[0].height, 20.0);
    }

    #[test]
    fn hit_test_finds_the_nearest_boundary() {
        let editor = Editor::new("abc");
        let layout = layout(&editor, style(100.0, false), measure);
        assert_eq!(layout.hit_test(&editor, 12.0, 5.0).caret, 1);
        assert_eq!(layout.hit_test(&editor, 2.0, 5.0).caret, 0);
        assert_eq!(layout.hit_test(&editor, 90.0, 5.0).caret, 3);
    }

    #[test]
    fn password_layout_uses_masked_positions() {
        let mut editor = Editor::new("ab").text_type(TextType::PasswordText);
        editor.set_cursor(Cursor::at(2));
        let layout = layout(&editor, style(100.0, false), measure);
        assert_eq!(layout.caret.x, 20.0);
        assert_eq!(layout.hit_test(&editor, 5.0, 0.0).caret, 1);
    }

    #[test]
    fn empty_text_still_has_one_line() {
        let editor = Editor::new("");
        let layout = layout(&editor, style(100.0, false), measure);
        assert_eq!(layout.lines.len(), 1);
        assert_eq!(layout.caret.x, 0.0);
    }
}
