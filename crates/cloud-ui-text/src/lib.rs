//! 自绘文本编辑核心：光标、选区、grapheme 编辑与 IME 组合。
//!
//! 这里不依赖窗口系统，也不负责绘制；`View` / `AppLayout` 把用户输入交给 [`Editor`]，
//! 再按它给出的 `text` / `cursor` / `preedit` 画文字、选区和光标。

use std::borrow::Cow;
use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

pub mod layout;
pub mod shaped;

pub use layout::{
    Caret, LayoutRect, LayoutStyle, Line, TextLayout, grapheme_shape, layout, layout_shaped,
};
pub use shaped::{ShapedGlyph, ShapedLine, ShapedText};

/// 密码模式每个 grapheme 显示的字符（半角星号）。
pub const MASK: &str = "*";

/// 光标在双向文字交界处画在哪一侧。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Affinity {
    /// 贴在前一个字符后面，正常输入后的状态。
    #[default]
    Before,
    /// 贴在后一个字符前面。
    After,
}

/// 一个选区：`anchor` 到 `caret`，两者相等时是普通光标。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Cursor {
    /// 输入与移动发生的位置。
    pub caret: usize,
    /// 选区的另一端。
    pub anchor: usize,
    /// 光标画在哪一侧。
    pub affinity: Affinity,
}

impl Cursor {
    /// 在 `pos` 放一个折叠光标。
    pub fn at(pos: usize) -> Self {
        Self {
            caret: pos,
            anchor: pos,
            affinity: Affinity::Before,
        }
    }

    /// 从 `anchor` 选到 `caret`。
    pub fn span(anchor: usize, caret: usize) -> Self {
        Self {
            caret,
            anchor,
            affinity: Affinity::Before,
        }
    }

    /// 选中整段文本，光标在末尾。
    pub fn all(text: &str) -> Self {
        Self::span(0, text.len())
    }

    /// 选区的字节范围。
    pub fn selection(self) -> Range<usize> {
        self.caret.min(self.anchor)..self.caret.max(self.anchor)
    }

    /// 是否有非空选区。
    pub fn has_selection(self) -> bool {
        self.caret != self.anchor
    }

    /// 移动光标；`extend` 为真时保留 `anchor`。
    pub fn move_to(&mut self, pos: usize, extend: bool) {
        self.move_to_side(pos, Affinity::Before, extend);
    }

    /// 移动光标并指定画在哪一侧。
    pub fn move_to_side(&mut self, pos: usize, affinity: Affinity, extend: bool) {
        (self.caret, self.affinity) = (pos, affinity);
        if !extend {
            self.anchor = pos;
        }
    }

    /// 文本外部变化后把两端夹到合法边界。
    pub fn clamp(self, text: &str) -> Self {
        let fit = |mut pos: usize| {
            pos = pos.min(text.len());
            while !text.is_char_boundary(pos) {
                pos -= 1;
            }
            pos
        };
        Self {
            caret: fit(self.caret),
            anchor: fit(self.anchor),
            affinity: self.affinity,
        }
    }
}

/// 输入法正在组合的文本；组合期间不进入正文。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Preedit {
    /// 组合串。
    pub text: String,
    /// 组合串内部的光标范围（字节）。
    pub cursor: Option<(usize, usize)>,
}

/// 整数输入中间态：只允许 0-9，数值不超过 `max`；空串允许。
fn integer_text_valid(text: &str, max: u32) -> bool {
    if text.is_empty() {
        return true;
    }
    let mut value: u64 = 0;
    for byte in text.bytes() {
        if !byte.is_ascii_digit() {
            return false;
        }
        value = value
            .saturating_mul(10)
            .saturating_add(u64::from(byte - b'0'));
        if value > u64::from(max) {
            return false;
        }
    }
    true
}

/// 数字模式的合法中间态：空串、`-`、`123`、`-123`、`123.`、`-123.45`。
///
/// 拒绝 `.`、`-.`、`.5`、`-.5`、`1.2.3`、`--1`、字母、空格等。
pub fn numeric_valid(text: &str) -> bool {
    let bytes = text.as_bytes();
    let start = usize::from(bytes.first() == Some(&b'-'));
    let mut digits = 0usize;
    let mut dot = false;
    for ch in text[start..].chars() {
        if ch.is_ascii_digit() {
            digits += 1;
        } else if ch == '.' {
            if dot || digits == 0 {
                return false;
            }
            dot = true;
        } else {
            return false;
        }
    }
    true
}

/// 密码文本的合法字符：ASCII 字母 / 数字 / 半角标点。
///
/// 中文、空格、全角标点、emoji 等都会被拒绝。
fn password_valid(text: &str) -> bool {
    text.chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch.is_ascii_punctuation())
}

/// 是否包含 emoji（含变体选择符、ZWJ、肤色、区域旗帜等）。
///
/// 没有引入 emoji 数据表，这里按 Unicode 表情块做保守判断；
/// 普通中文、拉丁字母与半角标点不受影响。
fn contains_emoji(text: &str) -> bool {
    text.chars().any(|ch| {
        matches!(
            ch as u32,
            0x1F000..=0x1FAFF   // 表情、象形符号、旗帜、肤色
                | 0x2600..=0x27BF // 杂项符号 / 装饰符号
                | 0x2B00..=0x2BFF // 杂项符号与箭头
                | 0xFE00..=0xFE0F // 变体选择符
                | 0x200D           // 零宽连接符
                | 0x20E3           // 组合用按键帽
                | 0xE0020..=0xE007F // 标签字符
        )
    })
}

/// 单行编辑框的文本类型。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TextType {
    /// 0：纯文本，接受任何文字但不含 emoji。
    #[default]
    PureText,
    /// 1：数值，只允许数字、最左侧负号与最多一个小数点。
    NumericText,
    /// 2：密码，只允许 ASCII 字母 / 数字 / 半角标点，显示为 `*`，禁止复制剪切粘贴。
    PasswordText,
    /// 3：富文本，纯文本再加上 emoji。
    RichText,
}

impl TextType {
    /// JSON / FFI 用的序号。
    pub const fn index(self) -> u8 {
        match self {
            Self::PureText => 0,
            Self::NumericText => 1,
            Self::PasswordText => 2,
            Self::RichText => 3,
        }
    }

    /// 从序号还原；超出 `0..=3` 返回 `None`。
    pub const fn from_index(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::PureText),
            1 => Some(Self::NumericText),
            2 => Some(Self::PasswordText),
            3 => Some(Self::RichText),
            _ => None,
        }
    }

    /// 是否数值模式。
    pub const fn is_numeric(self) -> bool {
        matches!(self, Self::NumericText)
    }

    /// 是否密码模式。
    pub const fn is_password(self) -> bool {
        matches!(self, Self::PasswordText)
    }

    /// 是否关闭输入法（数值 / 密码 / 整数范围都不走 IME）。
    pub const fn needs_ime_off(self, integer_range: bool) -> bool {
        self.is_numeric() || self.is_password() || integer_range
    }

    /// 一段整文本是否符合该类型。
    fn accepts(self, text: &str) -> bool {
        match self {
            Self::PureText => !contains_emoji(text),
            Self::NumericText => numeric_valid(text),
            Self::PasswordText => password_valid(text),
            Self::RichText => true,
        }
    }
}

/// 撤销栈里的一份正文与光标快照。
#[derive(Debug, Clone)]
struct Snapshot {
    text: String,
    cursor: Cursor,
}

/// 段落缩进的一次局部修改。
struct ParagraphEdit {
    at: usize,
    remove: usize,
    insert: &'static str,
}

/// 连续同类编辑合并成一次撤销。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HistoryKind {
    Insert,
    Delete,
    Indent,
    Other,
}

/// 撤销栈上限，避免长文本里无限累积快照。
const HISTORY_LIMIT: usize = 100;

/// 一块自绘文本编辑器的状态。
#[derive(Debug, Clone)]
pub struct Editor {
    text: String,
    cursor: Cursor,
    preedit: Option<Preedit>,
    revision: u64,
    text_type: TextType,
    integer_range: Option<(u32, u32)>,
    read_only: bool,
    max_length: Option<usize>,
    /// 每次撤销回退到的「编辑前」快照。
    history: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    /// 当前连续编辑的种类；相同种类不再入栈，等于把连打合并成一步。
    history_kind: Option<HistoryKind>,
}

impl Editor {
    /// 用一段文本建编辑器，光标在末尾。
    pub fn new(text: impl Into<String>) -> Self {
        let text = text.into();
        let cursor = Cursor::at(text.len());
        Self {
            text,
            cursor,
            preedit: None,
            revision: 0,
            text_type: TextType::default(),
            integer_range: None,
            read_only: false,
            max_length: None,
            history: Vec::new(),
            redo: Vec::new(),
            history_kind: None,
        }
    }

    /// 只允许 0-9 整数，且数值落在 `min..=max`；空串允许。
    ///
    /// 输入过程中只限制上限，`min` 在外部赋值 / 提交时校验。
    pub fn integer_range(mut self, range: Option<(u32, u32)>) -> Self {
        self.integer_range = range;
        self.validate_initial();
        self
    }

    /// 只读：仍可选择 / 复制 / 移动光标，但不能改正文。
    pub fn read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        if read_only {
            self.preedit = None;
        }
        self
    }

    /// 运行时切换只读（样式每帧可能来自绑定）。
    pub fn set_read_only(&mut self, read_only: bool) {
        self.read_only = read_only;
        if read_only {
            self.preedit = None;
        }
    }

    /// 运行时切换整数范围；已有文本不回溯校验。
    pub fn set_integer_range(&mut self, range: Option<(u32, u32)>) {
        self.integer_range = range;
    }

    /// 设置文本类型；初始文本不符合类型时清空，避免显示非法内容。
    pub fn text_type(mut self, text_type: TextType) -> Self {
        self.text_type = text_type;
        self.validate_initial();
        self
    }

    /// 最多允许的 grapheme 数。
    pub fn max_length(mut self, max_length: Option<usize>) -> Self {
        self.max_length = max_length;
        self
    }

    /// 运行时切换文本类型；已有文本不回溯校验。
    pub fn set_text_type(&mut self, text_type: TextType) {
        if self.text_type != text_type {
            self.text_type = text_type;
            self.preedit = None;
        }
    }

    /// 运行时切换最大长度；已有文本不截断。
    pub fn set_max_length(&mut self, max_length: Option<usize>) {
        self.max_length = max_length;
    }

    /// 初始文本按当前类型校验；数值 / 整数先 trim。
    fn validate_initial(&mut self) {
        let numeric = self.integer_range.is_some() || self.text_type.is_numeric();
        let text = if numeric {
            self.text.trim()
        } else {
            self.text.as_str()
        };
        let valid = if let Some((min, max)) = self.integer_range {
            integer_text_valid(text, max)
                && (text.is_empty() || text.parse::<u32>().is_ok_and(|value| value >= min))
        } else {
            self.text_type.accepts(text)
        };
        if !valid {
            self.text.clear();
            self.cursor = Cursor::at(0);
        } else if self.text != text {
            self.text = text.to_owned();
            self.cursor = self.cursor.clamp(&self.text);
        }
    }

    /// 正文。
    pub fn text(&self) -> &str {
        &self.text
    }

    /// 文本修订号；每次正文变化加一，布局缓存用。
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// 当前光标 / 选区。
    pub fn cursor(&self) -> Cursor {
        self.cursor
    }

    /// 直接设置光标；会夹到合法边界。
    pub fn set_cursor(&mut self, cursor: Cursor) {
        self.cursor = cursor.clamp(&self.text);
        self.history_kind = None;
    }

    /// 当前组合串。
    pub fn preedit(&self) -> Option<&Preedit> {
        self.preedit.as_ref()
    }

    /// 正文是否为空。
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// 是否密码模式。
    pub fn is_password(&self) -> bool {
        self.text_type.is_password()
    }

    /// 是否数字输入模式。
    pub fn is_numeric(&self) -> bool {
        self.text_type.is_numeric()
    }

    /// 显示用文本：密码模式每个 grapheme 换成一个半角星号。
    pub fn display_text(&self) -> Cow<'_, str> {
        if self.text_type.is_password() {
            Cow::Owned(MASK.repeat(self.text.graphemes(true).count()))
        } else {
            Cow::Borrowed(&self.text)
        }
    }

    /// 外部 data 改了文本：保留光标位置并夹到新文本里。
    ///
    /// 数值 / 整数范围先 trim 再按整段校验；其他类型按字符集校验。不合法时保持原文本。
    pub fn set_text(&mut self, text: &str) -> bool {
        let numeric = self.integer_range.is_some() || self.text_type.is_numeric();
        let text = if numeric { text.trim() } else { text };
        let valid = if let Some((min, max)) = self.integer_range {
            integer_text_valid(text, max)
                && (text.is_empty() || text.parse::<u32>().is_ok_and(|value| value >= min))
        } else {
            self.text_type.accepts(text)
        };
        if !valid {
            return false;
        }
        if self.text == text {
            self.cursor = self.cursor.clamp(text);
            return false;
        }
        self.text.clear();
        self.text.push_str(text);
        self.preedit = None;
        self.revision = self.revision.wrapping_add(1);
        self.cursor = self.cursor.clamp(text);
        // 外部赋值不是用户编辑，不能和撤销栈混在一起。
        self.history.clear();
        self.redo.clear();
        self.history_kind = None;
        true
    }

    /// 插入一段用户输入；替换选区、校验数字模式、截断到最大长度。
    pub fn insert(&mut self, input: &str) -> bool {
        if self.read_only {
            return false;
        }
        let range = self.cursor.selection();
        if !input.is_empty() {
            // 按「替换后的整段文本」判断，数字模式因此允许 `-` / 一个小数点的中间态。
            let mut candidate =
                String::with_capacity(self.text.len().saturating_sub(range.len()) + input.len());
            candidate.push_str(&self.text[..range.start]);
            candidate.push_str(input);
            candidate.push_str(&self.text[range.end..]);
            let accepted = if let Some((_, max)) = self.integer_range {
                integer_text_valid(&candidate, max)
            } else {
                self.text_type.accepts(&candidate)
            };
            if !accepted {
                return false;
            }
        } else {
            return false;
        }
        let selected = self.text[range.clone()].graphemes(true).count();
        let mut input = input;
        if let Some(max) = self.max_length {
            let total = self.text.graphemes(true).count();
            let allowed = max.saturating_sub(total.saturating_sub(selected));
            input = truncate_graphemes(input, allowed);
        }
        if input.is_empty() {
            return false;
        }
        self.preedit = None;
        let before = self.begin_edit(HistoryKind::Insert);
        self.replace(range, input);
        self.finish_edit(before, HistoryKind::Insert, true);
        true
    }

    /// 段落缩进 / 取消缩进：光标所在段落（有选区时为所有相交段落）加一级 `\t`。
    ///
    /// `outdent = true` 时去掉行首的一个制表符或最多四个空格。
    pub fn indent_paragraphs(&mut self, outdent: bool) -> bool {
        if self.read_only {
            return false;
        }
        self.preedit = None;
        let range = self.cursor.selection();
        let starts = paragraph_starts(&self.text, range);
        if starts.is_empty() {
            return false;
        }
        let mut edits: Vec<ParagraphEdit> = Vec::with_capacity(starts.len());
        for start in starts {
            if outdent {
                let rest = &self.text[start..];
                let remove = if rest.starts_with('\t') {
                    1
                } else {
                    let spaces = rest.bytes().take_while(|byte| *byte == b' ').count();
                    if spaces == 0 {
                        continue;
                    }
                    spaces.min(4)
                };
                edits.push(ParagraphEdit {
                    at: start,
                    remove,
                    insert: "",
                });
            } else {
                edits.push(ParagraphEdit {
                    at: start,
                    remove: 0,
                    insert: "\t",
                });
            }
        }
        if edits.is_empty() {
            return false;
        }
        let anchor = map_edit_position(self.cursor.anchor, &edits);
        let caret = map_edit_position(self.cursor.caret, &edits);
        let before = self.begin_edit(HistoryKind::Indent);
        let mut text = String::with_capacity(self.text.len() + edits.len() * 4);
        let mut last = 0;
        for edit in &edits {
            text.push_str(&self.text[last..edit.at]);
            text.push_str(edit.insert);
            last = edit.at + edit.remove;
        }
        text.push_str(&self.text[last..]);
        if text == self.text {
            self.history_kind = None;
            return false;
        }
        let max = text.len();
        self.text = text;
        self.cursor = Cursor::span(anchor.min(max), caret.min(max));
        self.revision = self.revision.wrapping_add(1);
        self.finish_edit(before, HistoryKind::Indent, true);
        true
    }

    /// 退格：删除选区或前一个 grapheme。
    pub fn backspace(&mut self) -> bool {
        if self.read_only {
            return false;
        }
        self.preedit = None;
        if !self.cursor.has_selection() {
            self.cursor.anchor = prev_grapheme(&self.text, self.cursor.caret);
        }
        let before = self.begin_edit(HistoryKind::Delete);
        let changed = self.delete_selection();
        self.finish_edit(before, HistoryKind::Delete, changed);
        changed
    }

    /// 向前删除：删除选区或后一个 grapheme。
    pub fn delete(&mut self) -> bool {
        if self.read_only {
            return false;
        }
        self.preedit = None;
        if !self.cursor.has_selection() {
            self.cursor.anchor = next_grapheme(&self.text, self.cursor.caret);
        }
        let before = self.begin_edit(HistoryKind::Delete);
        let changed = self.delete_selection();
        self.finish_edit(before, HistoryKind::Delete, changed);
        changed
    }

    /// Ctrl+Backspace：删除选区或前一个词。
    pub fn delete_word_left(&mut self) -> bool {
        if self.read_only {
            return false;
        }
        self.preedit = None;
        if !self.cursor.has_selection() {
            self.cursor.anchor = prev_word(&self.text, self.cursor.caret);
        }
        let before = self.begin_edit(HistoryKind::Delete);
        let changed = self.delete_selection();
        self.finish_edit(before, HistoryKind::Delete, changed);
        changed
    }

    /// Ctrl+Delete：删除选区或后一个词（连同词后的空格 / 制表符）。
    pub fn delete_word_right(&mut self) -> bool {
        if self.read_only {
            return false;
        }
        self.preedit = None;
        if !self.cursor.has_selection() {
            let mut end = next_word(&self.text, self.cursor.caret);
            while let Some(ch) = self.text[end..].chars().next() {
                if ch == ' ' || ch == '\t' {
                    end += ch.len_utf8();
                } else {
                    break;
                }
            }
            self.cursor.anchor = end;
        }
        let before = self.begin_edit(HistoryKind::Delete);
        let changed = self.delete_selection();
        self.finish_edit(before, HistoryKind::Delete, changed);
        changed
    }

    /// 全选。
    pub fn select_all(&mut self) {
        self.cursor = Cursor::all(&self.text);
        self.history_kind = None;
    }

    /// 把光标移到字节位置；`extend` 保留 / 扩展选区。
    pub fn move_to(&mut self, pos: usize, extend: bool) {
        self.cursor.move_to(pos, extend);
        self.history_kind = None;
    }

    /// 左右移动；`word` 按词，`extend` 保留选区。
    pub fn move_horizontal(&mut self, right: bool, word: bool, extend: bool) {
        let pos = match (right, word) {
            (true, true) => next_word(&self.text, self.cursor.caret),
            (false, true) => prev_word(&self.text, self.cursor.caret),
            (true, false) => next_grapheme(&self.text, self.cursor.caret),
            (false, false) => prev_grapheme(&self.text, self.cursor.caret),
        };
        self.cursor.move_to(pos, extend);
        self.history_kind = None;
    }

    /// 移到正文开头；多行布局接入后再按当前行细化。
    pub fn move_home(&mut self, extend: bool) {
        self.cursor.move_to(0, extend);
        self.history_kind = None;
    }

    /// 移到正文末尾；多行布局接入后再按当前行细化。
    pub fn move_end(&mut self, extend: bool) {
        self.cursor.move_to(self.text.len(), extend);
        self.history_kind = None;
    }

    /// 选中的文本。
    pub fn selected_text(&self) -> Option<&str> {
        let range = self.cursor.selection();
        (!range.is_empty()).then(|| &self.text[range])
    }

    /// 复制选区；密码文本禁止复制。
    pub fn copy(&self) -> Option<&str> {
        if self.text_type.is_password() {
            return None;
        }
        self.selected_text()
    }

    /// 剪切选区；密码文本禁止剪切。
    pub fn cut(&mut self) -> Option<String> {
        if self.read_only || self.text_type.is_password() {
            return None;
        }
        let range = self.cursor.selection();
        if range.is_empty() {
            return None;
        }
        self.preedit = None;
        let before = self.begin_edit(HistoryKind::Other);
        let cut = self.text[range.clone()].to_owned();
        self.text.replace_range(range.clone(), "");
        self.revision = self.revision.wrapping_add(1);
        self.cursor = Cursor::at(range.start);
        self.finish_edit(before, HistoryKind::Other, true);
        Some(cut)
    }

    /// 粘贴文本；密码文本禁止粘贴到框里。
    pub fn paste(&mut self, text: &str) -> bool {
        if self.text_type.is_password() {
            return false;
        }
        self.insert(text)
    }

    /// 是否还能撤销。
    pub fn can_undo(&self) -> bool {
        !self.history.is_empty()
    }

    /// 是否还能重做。
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// 撤销上一步（连续输入 / 删除算一步）。
    pub fn undo(&mut self) -> bool {
        if self.read_only {
            return false;
        }
        let Some(snapshot) = self.history.pop() else {
            return false;
        };
        self.redo.push(Snapshot {
            text: self.text.clone(),
            cursor: self.cursor,
        });
        self.restore(snapshot);
        true
    }

    /// 重做被撤销的一步。
    pub fn redo(&mut self) -> bool {
        if self.read_only {
            return false;
        }
        let Some(snapshot) = self.redo.pop() else {
            return false;
        };
        self.history.push(Snapshot {
            text: self.text.clone(),
            cursor: self.cursor,
        });
        self.restore(snapshot);
        true
    }

    /// 设置输入法组合串；空串结束组合。
    pub fn set_preedit(&mut self, text: impl Into<String>, cursor: Option<(usize, usize)>) {
        if self.read_only {
            self.preedit = None;
            return;
        }
        let text = text.into();
        if text.is_empty() || !self.text_type.accepts(&text) {
            // 密码 / 纯文本不接受含非法字符的组合串，避免组合期间显示中文或 emoji。
            self.preedit = None;
            return;
        }
        let cursor = cursor
            .map(|(a, b)| (boundary(&text, a), boundary(&text, b)))
            .filter(|(a, b)| a <= b);
        self.preedit = Some(Preedit { text, cursor });
    }

    /// 提交组合串并清除组合状态。
    pub fn commit_preedit(&mut self) -> bool {
        if self.read_only {
            self.preedit = None;
            return false;
        }
        let Some(preedit) = self.preedit.take() else {
            return false;
        };
        self.insert(&preedit.text);
        true
    }

    /// 取消组合。
    pub fn cancel_preedit(&mut self) -> bool {
        self.preedit.take().is_some()
    }

    /// `pos` 所在的词；双击选词用。
    pub fn word_at(&self, pos: usize) -> Range<usize> {
        word_at(&self.text, pos)
    }

    /// 编辑前调用：同类连续编辑只保留第一次的快照。
    fn begin_edit(&mut self, kind: HistoryKind) -> Option<Snapshot> {
        self.redo.clear();
        if self.history_kind == Some(kind) {
            return None;
        }
        Some(Snapshot {
            text: self.text.clone(),
            cursor: self.cursor,
        })
    }

    /// 编辑后调用：正文没变就丢弃快照，变了才入栈。
    fn finish_edit(&mut self, before: Option<Snapshot>, kind: HistoryKind, changed: bool) {
        if !changed {
            self.history_kind = None;
            return;
        }
        if let Some(snapshot) = before {
            if self.history.len() >= HISTORY_LIMIT {
                self.history.remove(0);
            }
            self.history.push(snapshot);
        }
        self.history_kind = Some(kind);
    }

    fn restore(&mut self, snapshot: Snapshot) {
        self.text = snapshot.text;
        self.cursor = snapshot.cursor.clamp(&self.text);
        self.preedit = None;
        self.revision = self.revision.wrapping_add(1);
        self.history_kind = None;
    }

    fn delete_selection(&mut self) -> bool {
        let range = self.cursor.selection();
        if range.is_empty() {
            return false;
        }
        self.text.replace_range(range.clone(), "");
        self.revision = self.revision.wrapping_add(1);
        self.cursor = Cursor::at(range.start);
        true
    }

    fn replace(&mut self, range: Range<usize>, insert: &str) {
        self.text.replace_range(range.clone(), insert);
        self.revision = self.revision.wrapping_add(1);
        self.cursor = Cursor::at(range.start + insert.len());
    }
}

/// 与选区相交的每个段落起点（段落由 `\n` 分隔）；空选区取光标所在段落。
fn paragraph_starts(text: &str, range: Range<usize>) -> Vec<usize> {
    let len = text.len();
    let empty = range.start == range.end;
    let mut starts = Vec::new();
    let mut start = 0;
    loop {
        let end = text[start..].find('\n').map_or(len, |at| start + at);
        let include = if empty {
            range.start >= start && range.start <= end
        } else {
            start < range.end && end > range.start
        };
        if include {
            starts.push(start);
            if empty {
                break;
            }
        }
        if end >= len {
            break;
        }
        start = end + 1;
    }
    starts
}

/// 把缩进前的光标位置映射到缩进后的位置。
fn map_edit_position(pos: usize, edits: &[ParagraphEdit]) -> usize {
    let mut delta: isize = 0;
    for edit in edits {
        if pos < edit.at {
            break;
        }
        let removed_end = edit.at + edit.remove;
        if pos < removed_end {
            return (edit.at as isize + delta + edit.insert.len() as isize).max(0) as usize;
        }
        delta += edit.insert.len() as isize - edit.remove as isize;
    }
    (pos as isize + delta).max(0) as usize
}

/// 删掉选区或前后一个 grapheme 的复制实现，供 [`Editor`] 使用。
fn truncate_graphemes(text: &str, max: usize) -> &str {
    if max == 0 {
        return "";
    }
    match text.grapheme_indices(true).nth(max) {
        Some((at, _)) => &text[..at],
        None => text,
    }
}

fn boundary(text: &str, mut pos: usize) -> usize {
    pos = pos.min(text.len());
    while !text.is_char_boundary(pos) {
        pos -= 1;
    }
    pos
}

/// 前一个 grapheme 的起点。
pub fn prev_grapheme(text: &str, pos: usize) -> usize {
    text[..pos]
        .grapheme_indices(true)
        .next_back()
        .map_or(0, |(at, _)| at)
}

/// 后一个 grapheme 的终点。
pub fn next_grapheme(text: &str, pos: usize) -> usize {
    pos + text[pos..].graphemes(true).next().map_or(0, str::len)
}

fn is_word(segment: &str) -> bool {
    segment.chars().any(char::is_alphanumeric)
}

/// 上一个词的起点。
pub fn prev_word(text: &str, pos: usize) -> usize {
    text[..pos]
        .split_word_bound_indices()
        .rev()
        .find(|(_, word)| is_word(word))
        .map_or(0, |(at, _)| at)
}

/// 下一个词的终点。
pub fn next_word(text: &str, pos: usize) -> usize {
    text[pos..]
        .split_word_bound_indices()
        .find(|(_, word)| is_word(word))
        .map_or(text.len(), |(at, word)| pos + at + word.len())
}

/// `pos` 所在的词；没有词时是空范围。
pub fn word_at(text: &str, pos: usize) -> Range<usize> {
    // 中文没有空格，按连续的 CJK 字符选一段，而不是只选一个字。
    if let Some((at, ch)) = text
        .char_indices()
        .find(|(at, ch)| *at <= pos && pos < *at + ch.len_utf8())
        && is_cjk(ch)
    {
        let mut start = at;
        let mut end = at + ch.len_utf8();
        for (before, ch) in text[..start].char_indices().rev() {
            if is_cjk(ch) {
                start = before;
            } else {
                break;
            }
        }
        for (_, ch) in text[end..].char_indices() {
            if is_cjk(ch) {
                end += ch.len_utf8();
            } else {
                break;
            }
        }
        return start..end;
    }
    let mut last = 0..0;
    for (at, word) in text.split_word_bound_indices() {
        last = at..at + word.len();
        if pos < at + word.len() {
            break;
        }
    }
    last
}

fn is_cjk(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0x20000..=0x2FA1F
    )
}

#[cfg(test)]
mod tests;
