//! 以词定字模式：Ctrl + 主键盘 `/` 把当前高亮的纯中文候选按汉字拆成单字，按序号直接上屏；
//! 候选窗口保持显示，直到再按 Ctrl + `/` 退出或 Esc 关闭整个候选窗口。

use cloudime_core::{Candidate, CandidateKind, CandidateLayout};
use cloudime_platform::LayoutMode;
use cloudime_platform::protocol::{KeyEvent, PreeditSegment};

use super::Router;
use super::composed::Composed;
use super::key::Effect;
use super::key::codes;

/// 进入以词定字模式时记下的拆分结果与原始预编辑。
pub(super) struct WordLocate {
    /// 拆出来的单字候选（按首次出现顺序去重）。
    pub(super) items: Vec<Candidate>,

    /// 进入时的拼音行，退出前保持不变；以词定字模式期间帧里不下发拼音串（候选窗与目标窗口都隐藏）。
    pub(super) preedit: Vec<PreeditSegment>,

    /// 进入时的拼音光标位置。
    pub(super) cursor: usize,
}

/// 是不是汉字（与 Core 的整句分词一致：CJK 统一表意文字各区）。
fn is_han(c: char) -> bool {
    matches!(
        c as u32,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x323AF
    )
}

/// 纯中文候选：非空且每个字符都是汉字。
pub(super) fn is_pure_chinese(text: &str) -> bool {
    !text.is_empty() && text.chars().all(is_han)
}

/// 是不是 Ctrl + 主键盘 `/`（不带 Alt / Win / Shift；小键盘除号不算）。
fn is_ctrl_slash(event: &KeyEvent) -> bool {
    event.virtual_key == codes::SLASH
        && event.modifiers.ctrl
        && !event.modifiers.alt
        && !event.modifiers.win
        && !event.modifiers.shift
        && !event.modifiers.menu
}

impl Router {
    /// Ctrl + `/`：进入 / 退出以词定字模式；不适用（没组句、非普通候选、高亮候选不是纯中文）时
    /// 返回 `None` 交给后续流程，适用时返回 `Some(Effect)`。
    pub(super) fn word_locate_toggle(&mut self, event: &KeyEvent) -> Option<Effect> {
        if !is_ctrl_slash(event) {
            return None;
        }
        if !self.composing() {
            return None;
        }
        if self.u_mode.is_some()
            || self.i_mode
            || self.engine.expression_mode()
            || self.engine.calculator()
            || self.engine.raw_mode()
        {
            return Some(Effect::Navigated);
        }
        if self.enter_word_locate() {
            Some(Effect::Changed(None))
        } else {
            Some(Effect::Navigated)
        }
    }

    /// 进入以词定字模式：把当前**高亮候选项**（必须是纯中文且至少两个字）按汉字拆开（去重保序），
    /// 保留原本的预编辑与拼音光标；高亮候选不是纯中文、或只是单个汉字时不进入。
    fn enter_word_locate(&mut self) -> bool {
        let Some(Composed::Candidates {
            preedit,
            cursor,
            layout,
        }) = self.composed.as_ref()
        else {
            return false;
        };
        let Some(highlighted) = layout.candidate(self.highlight) else {
            return false;
        };
        if !is_pure_chinese(&highlighted.text) || highlighted.text.chars().count() < 2 {
            return false;
        }
        let mut seen: Vec<char> = Vec::new();
        let mut items: Vec<Candidate> = Vec::new();
        for ch in highlighted.text.chars() {
            if seen.contains(&ch) {
                continue;
            }
            seen.push(ch);
            items.push(Candidate {
                text: ch.to_string(),
                display: None,
                kind: CandidateKind::Chinese,
                syllables: Vec::new(),
                reading: None,
                syllable_correction: None,
                auxiliary: None,
                auxiliary_typed: None,
            });
        }
        let preedit = preedit.clone();
        let cursor = *cursor;
        self.word_locate = Some(WordLocate {
            items,
            preedit,
            cursor,
        });
        self.highlight = 0;
        self.show_more = false;
        self.hover_cell = None;
        self.navigated = false;
        true
    }

    /// 以词定字模式下重建候选页（保留拼音行与当前高亮 / 页码）。
    pub(super) fn recompose_word_locate(&mut self) {
        let Some(locate) = self.word_locate.as_ref() else {
            return;
        };
        let items = locate.items.clone();
        let preedit = locate.preedit.clone();
        let cursor = locate.cursor;
        let page_size = self.page_size();
        self.highlight = self.highlight.min(items.len().saturating_sub(1));
        self.navigated = false;
        self.show_more = false;
        self.hover_cell = None;
        self.candidate_weights.clear();
        self.stop_rescoring();
        self.composed = Some(Composed::Candidates {
            preedit,
            cursor,
            layout: CandidateLayout::new(items, page_size),
        });
        self.mark_script_candidates_dirty();
    }

    /// 退出以词定字模式，回到原来的拼音候选。
    pub(super) fn exit_word_locate(&mut self) {
        self.word_locate = None;
        self.pending_close = None;
    }

    /// 以词定字模式下直接上屏第 `index` 个汉字；不改原拼音组句，候选窗继续保留。
    pub(super) fn word_commit_candidate(&mut self, index: usize) -> Option<String> {
        self.word_locate.as_ref()?;
        let text = self.layout_candidate(index)?.text;
        self.engine.commit_symbol(&text);
        Some(text)
    }

    /// 以词定字模式下的按键分派。
    pub(super) fn word_locate_key(&mut self, event: &KeyEvent) -> Effect {
        if is_ctrl_slash(event) {
            self.exit_word_locate();
            return Effect::Changed(None);
        }
        if event.virtual_key == codes::ESCAPE {
            self.word_locate = None;
            self.pending_close = None;
            self.engine.clear();
            return Effect::Changed(None);
        }
        if event.modifiers.has_command_key() {
            return Effect::Passthrough;
        }
        // 退格 / 删除 / 回车保持原有文本编辑功能：直接让 DLL 删光标前 / 后的字符或在光标处插入换行，
        // 不消耗原拼音组句，候选窗口继续保留。Caps Lock 重映射退格注入的也是 VK_BACK，走同一条路。
        match event.virtual_key {
            codes::BACK => {
                self.delete_before = 1;
                return Effect::Changed(None);
            }
            codes::DELETE => {
                self.delete_after = 1;
                return Effect::Changed(None);
            }
            codes::RETURN => {
                self.engine.commit_symbol("\r\n");
                return Effect::Changed(Some("\r\n".to_owned()));
            }
            _ => {}
        }
        let vertical = self.config.layout == LayoutMode::Vertical;
        let reversed = vertical && self.reversed_vertical();
        match event.virtual_key {
            codes::PRIOR => {
                self.page(-1);
                return Effect::Navigated;
            }
            codes::NEXT => {
                self.page(1);
                return Effect::Navigated;
            }
            codes::UP if vertical => {
                self.move_highlight(if reversed { 1 } else { -1 });
                return Effect::Navigated;
            }
            codes::DOWN if vertical => {
                self.move_highlight(if reversed { -1 } else { 1 });
                return Effect::Navigated;
            }
            codes::LEFT if !vertical => {
                self.move_highlight(-1);
                return Effect::Navigated;
            }
            codes::RIGHT if !vertical => {
                self.move_highlight(1);
                return Effect::Navigated;
            }
            codes::LEFT => {
                self.page(-1);
                return Effect::Navigated;
            }
            codes::RIGHT => {
                self.page(1);
                return Effect::Navigated;
            }
            codes::UP => {
                self.page(-1);
                return Effect::Navigated;
            }
            codes::DOWN => {
                self.page(1);
                return Effect::Navigated;
            }
            _ => {}
        }
        // 数字键：选当前页对应汉字并直接上屏；候选窗保留。
        if let Some(digit) = codes::digit(event) {
            if let Some(index) = self.slot_index(digit)
                && let Some(text) = self.commit_index(index)
            {
                return Effect::Changed(Some(text));
            }
            return Effect::Navigated;
        }
        // 空格：按「智能符号」开关决定是普通空格还是走智能符号规则。
        if event.virtual_key == codes::SPACE {
            if self.config.smart_symbols && self.start_smart_space() {
                return Effect::Changed(None);
            }
            return self.commit_plain_space();
        }
        // 标点键：只上屏对应标点 / 符号，不选候选、不清组句，窗口继续保留。
        if let Some(c) = event
            .character
            .filter(|c| !c.is_control() && (!c.is_alphanumeric() && !c.is_whitespace()))
        {
            return match self.apply_punctuation(c, event) {
                Effect::Changed(Some(text)) => Effect::Changed(Some(text)),
                Effect::Passthrough => Effect::Changed(Some(c.to_string())),
                Effect::Changed(None) | Effect::Navigated => Effect::Navigated,
            };
        }
        // 其余键在以词定字模式下吞掉，不修改原拼音组句。
        Effect::Navigated
    }
}
