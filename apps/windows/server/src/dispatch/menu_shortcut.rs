//! 候选窗口显示时的 Menu 辅助快捷键：快速定位与快速以词定字。
//!
//! Menu（VK_APPS）在候选窗口显示时被 TSF 当作辅助修饰键并吞掉自身按键；这里只处理只按 Menu 的
//! 组合键。不在适用模式时也把组合键吃掉（返回 `Navigated`），避免 Menu 已被吞掉后字母 / 数字漏进应用。

use cloudime_core::CandidateKind;
use cloudime_platform::protocol::KeyEvent;

use super::Router;
use super::key::{Effect, codes};
use super::word_locate::is_pure_chinese;

impl Router {
    /// 只按 Menu 的按键：快速定位（数字选当前页 / 字母定位输入字母串光标）或快速以词定字（`[` / `]`）。
    pub(super) fn apply_menu_shortcut(&mut self, event: &KeyEvent) -> Effect {
        if !event.modifiers.is_menu_only() {
            return Effect::Passthrough;
        }
        let vk = event.virtual_key;
        if vk == codes::LEFT_BRACKET || vk == codes::RIGHT_BRACKET {
            return self.menu_word_select(vk == codes::RIGHT_BRACKET);
        }
        if self.menu_shortcut_excluded() || self.show_more {
            return Effect::Navigated;
        }
        if let Some(digit) = codes::digit_virtual_key(vk) {
            if let Some(index) = self.slot_index(digit)
                && self.highlight != index
            {
                self.highlight = index;
                self.navigated = true;
            }
            return Effect::Navigated;
        }
        if (0x41..=0x5A).contains(&vk) {
            let letter = (vk as u8 as char).to_ascii_lowercase();
            if self.engine.move_cursor_after_letter(letter) {
                return Effect::Changed(None);
            }
        }
        Effect::Navigated
    }

    /// 快速以词定字：Menu + `[` 取当前高亮候选第一个字、Menu + `]` 取最后一个字。
    /// 只对纯中文候选项有效，自定义短语跳过；不适用时也吃掉按键。
    fn menu_word_select(&mut self, last: bool) -> Effect {
        if self.menu_shortcut_excluded() {
            return Effect::Navigated;
        }
        let Some(candidate) = self.layout_candidate(self.highlight) else {
            return Effect::Navigated;
        };
        if candidate.kind == CandidateKind::Custom || !is_pure_chinese(&candidate.text) {
            return Effect::Navigated;
        }
        let ch = if last {
            candidate.text.chars().next_back()
        } else {
            candidate.text.chars().next()
        };
        let Some(ch) = ch else {
            return Effect::Navigated;
        };
        let mut buffer = [0u8; 4];
        let text = ch.encode_utf8(&mut buffer);
        let commit = self.engine.commit_excerpt(&candidate, text);
        Effect::Changed(commit.map(|text| self.apply_candidate_spacing(&candidate, text)))
    }

    /// 这些模式下 Menu 快捷键不生效：u / v / i / 逐字输入 / 以词定字 / 翻译 Tip 释义选择。
    fn menu_shortcut_excluded(&self) -> bool {
        self.u_mode.is_some()
            || self.i_mode
            || self.word_locate.is_some()
            || self.engine.character_input()
            || self.engine.expression_mode()
            || self.engine.calculator()
            || self.translate.choices().is_some()
    }
}
