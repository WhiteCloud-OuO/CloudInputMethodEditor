//! u 模式：符号快速输入、`u@` 拆字与 `u#` Unicode 码点输入（十进制或 `0x` 十六进制）。
//!
//! 进入后默认是字母输入（兼容混输）或符号输入：符号输入时候选窗口固定六类符号，
//! 旁边挂一张四排键盘格子（复用候选窗的辅助窗口资产）；第二个键是字母时退出符号窗口，
//! 接回普通拼音 / 中英混输；其余按键按符号表上屏。具体映射在 [`mapping`] 里。
//!
//! 裸 `u` 紧跟 `@` 进入拆字模式（`u@mumu` → 林），紧跟 `#` 进入 Unicode 码点模式
//! （十进制 `u#20113` 或 `0x` 十六进制 `u#0x4e91` → 云）。两种模式都由这里维护查询串并直接生成候选，
//! 不改变 Core 的学习逻辑。

mod mapping;

use cloudime_core::{Candidate, CandidateKind};
use cloudime_platform::LayoutMode;
use cloudime_platform::input_schemes::{KeyCap, KeyMapLayout};
use cloudime_platform::protocol::KeyEvent;

use self::mapping::{GreekState, KEY_ROWS, Kana, SymbolCategory};
use super::Router;
use super::key::Effect;

/// u 模式的子状态。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum UModeKind {
    /// 字母输入态：`u + ndo` 走中英混输，裸 `u` 时 Space 切符号、@/# 进拆字 / 码点。
    #[default]
    Letter,

    /// 符号输入态：六类固定符号 + 四排键盘格子。
    Symbol,

    /// `u@` 拆字输入态。
    Chaizi,

    /// `u#` Unicode 码点输入态（十进制或 `0x` 十六进制）。
    Unicode,
}

/// u 模式的状态：当前子状态、高亮分类、假名种类、制表符/箭头映射套数、希腊重音/隔音状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct UMode {
    kind: UModeKind,
    category: usize,
    kana: Kana,
    variant: usize,
    greek: GreekState,

    /// `u@` / `u#` 当前输入的查询串。
    query: String,

    /// 刚进入符号输入态（或从 `u@`/`u#` 退格回来）、还没按过别的有效键：
    /// 无混输时直接进符号态，也要靠它把裸 `u` 后紧跟的 `@`/`#` 留给拆字 / 码点入口，
    /// 而不会抢后续按键里的 `@`（符号表里它是正常符号键）。
    fresh_prefix: bool,
}

impl Default for UMode {
    fn default() -> Self {
        Self {
            kind: UModeKind::Letter,
            category: 0,
            kana: Kana::default(),
            variant: 0,
            greek: GreekState::default(),
            query: String::new(),
            fresh_prefix: false,
        }
    }
}

/// 拆字查询返回的候选上限（和青简一致）。
pub(super) const CHAIZI_LIMIT: usize = 50;

/// 拆字查询串上限，避免长串在每次按键时重扫全表。
const CHAIZI_QUERY_MAX: usize = 64;

/// 十进制码点串上限（`unicode_code_point` 最多接受 8 位）。
const UNICODE_DECIMAL_MAX: usize = 8;

/// `0x` 后面的十六进制位数上限（与十进制一样最多 8 位）。
const UNICODE_HEX_DIGITS_MAX: usize = 8;

/// `u#` 查询串追加一个字符：十进制数字或 `0` 开头的 `0x` / `0X` 十六进制。
fn push_unicode_query(query: &mut String, c: char) -> bool {
    if query.starts_with("0x") || query.starts_with("0X") {
        if !c.is_ascii_hexdigit() || query.len() >= 2 + UNICODE_HEX_DIGITS_MAX {
            return false;
        }
        query.push(c);
        return true;
    }
    if query == "0" && matches!(c, 'x' | 'X') {
        query.push(c);
        return true;
    }
    if c.is_ascii_digit() && query.len() < UNICODE_DECIMAL_MAX {
        query.push(c);
        return true;
    }
    false
}

impl UMode {
    pub(super) fn kind(&self) -> UModeKind {
        self.kind
    }

    /// 是不是符号输入态（候选六类 + 符号窗口）。
    pub(super) fn is_symbol(&self) -> bool {
        self.kind == UModeKind::Symbol
    }

    /// 是不是字母输入态（其余态统一走 [`Router::u_mode_key`]）。
    pub(super) fn is_letter(&self) -> bool {
        self.kind == UModeKind::Letter
    }

    /// 是不是 `u@` / `u#` 查询输入态。
    pub(super) fn is_input(&self) -> bool {
        matches!(self.kind, UModeKind::Chaizi | UModeKind::Unicode)
    }

    /// 启动拆字 / 码点子模式；调用方保证在裸 `u` 状态。
    fn enter_input(&mut self, kind: UModeKind) {
        self.kind = kind;
        self.query.clear();
        self.fresh_prefix = false;
    }

    /// 子模式里按下一个普通可打印键（数字 / 字母 / 符号）；返回是否改动了查询串。
    fn push_input(&mut self, c: char) -> bool {
        match self.kind {
            UModeKind::Chaizi => {
                let c = if c.is_ascii_alphabetic() {
                    c.to_ascii_lowercase()
                } else if c == '\'' {
                    c
                } else {
                    return false;
                };
                if self.query.chars().count() >= CHAIZI_QUERY_MAX {
                    return false;
                }
                self.query.push(c);
                true
            }
            UModeKind::Unicode => push_unicode_query(&mut self.query, c),
            UModeKind::Letter | UModeKind::Symbol => false,
        }
    }

    /// 子模式里按退格：删查询串最后一个字符；查询串已经空了返回 `false`。
    fn pop_input(&mut self) -> bool {
        self.query.pop().is_some()
    }

    /// 查询串删空后退回进入 `@` / `#` 之前的基础态（带着裸 `u`）。
    fn reset_to_base(&mut self, kind: UModeKind) {
        self.kind = kind;
        self.query.clear();
        self.fresh_prefix = true;
    }

    /// `u@` / `u#` 子模式的预编辑正文。
    pub(super) fn preedit_text(&self) -> String {
        match self.kind {
            UModeKind::Chaizi => format!("u@{}", self.query),
            UModeKind::Unicode => format!("u#{}", self.query),
            UModeKind::Letter | UModeKind::Symbol => "u".to_owned(),
        }
    }

    /// 拆字 / 码点子模式的候选；别的状态返回空。
    pub(super) fn input_candidates(&self) -> Vec<Candidate> {
        match self.kind {
            UModeKind::Chaizi => chaizi_candidates(&self.query),
            UModeKind::Unicode => unicode_candidates(&self.query),
            UModeKind::Letter | UModeKind::Symbol => Vec::new(),
        }
    }

    /// 当前分类。
    fn category(&self) -> SymbolCategory {
        SymbolCategory::ALL[self.category.min(SymbolCategory::ALL.len() - 1)]
    }

    /// 当前分类下标（跨页高亮用）。
    pub(super) fn category_index(&self) -> usize {
        self.category.min(SymbolCategory::ALL.len() - 1)
    }

    /// 方向键移动分类；越界夹住。
    pub(super) fn move_category(&mut self, delta: isize) {
        self.category = (self.category as isize + delta)
            .clamp(0, SymbolCategory::ALL.len() as isize - 1) as usize;
    }

    /// 数字键 / 鼠标点分类。
    pub(super) fn set_category(&mut self, index: usize) {
        self.category = index.min(SymbolCategory::ALL.len() - 1);
    }

    /// Tab：假名切平/片，制表符|箭头循环映射；别的分类不动。
    pub(super) fn tab(&mut self) {
        match self.category() {
            SymbolCategory::Kana => self.kana = self.kana.toggle(),
            SymbolCategory::TabArrow => self.variant = (self.variant + 1) % 2,
            _ => {}
        }
    }

    /// 符号窗口里的六条候选。
    pub(super) fn candidates(&self) -> Vec<Candidate> {
        SymbolCategory::ALL
            .iter()
            .map(|category| Candidate {
                text: category.label().to_owned(),
                display: Some(category.label().to_owned()),
                kind: CandidateKind::Shortcut,
                syllables: Vec::new(),
                reading: None,
                auxiliary: None,
                auxiliary_typed: None,
                syllable_correction: None,
            })
            .collect()
    }

    /// 符号输入窗口的四排键位。
    pub(super) fn layout(&self) -> KeyMapLayout {
        let rows = KEY_ROWS
            .iter()
            .map(|row| row.chars().map(|key| self.key_cap(key)).collect())
            .collect();
        let footer = match self.category() {
            SymbolCategory::Kana => "按下Tab切换\n平假名/片假名".to_owned(),
            SymbolCategory::Cyrillic => "Ё/ё 在前斜杠键".to_owned(),
            SymbolCategory::TabArrow => "按下Tab切换\n制表符/箭头".to_owned(),
            // 没有提示也留一行，符号窗口高度不随分类跳。
            _ => String::new(),
        };
        KeyMapLayout {
            rows,
            zero_initials: Vec::new(),
            footer: Some(footer),
            symbol: true,
            fallback_family: None,
            fallback_first: self.category() == SymbolCategory::Kana,
            roots: false,
            roots_pua: false,
        }
    }

    /// 符号窗口右侧的键位映射（特殊候选窗口把辅助窗口合进来用）：当前分类的键盘 + 补充字体。
    pub(super) fn symbol_layout(&self, symbol_font: &str, japanese_font: &str) -> KeyMapLayout {
        let mut layout = self.layout();
        // 假名用日文补充字体，其余符号用符号补充字体；主字体能显示时不会用到它。
        let family = if self.category() == SymbolCategory::Kana {
            japanese_font
        } else {
            symbol_font
        };
        layout.fallback_family = Some(family.trim().to_owned()).filter(|family| !family.is_empty());
        layout
    }

    fn key_cap(&self, key: char) -> KeyCap {
        let label = key.to_string();
        let normal = mapping::symbol(
            self.category(),
            self.kana,
            self.variant,
            self.greek,
            &label,
            false,
        )
        .unwrap_or_default();
        let shifted = mapping::symbol(
            self.category(),
            self.kana,
            self.variant,
            self.greek,
            &label,
            true,
        )
        .unwrap_or_default();
        KeyCap {
            key: label,
            initial: String::new(),
            mapping: normal.to_owned(),
            shifted: shifted.to_owned(),
        }
    }

    /// 当前分类里这个键对应的上屏符号（Shift 取上档；没有上档就不出符号）。
    pub(super) fn symbol(&self, event: &KeyEvent) -> Option<&'static str> {
        let key = key_label(event.virtual_key)?;
        mapping::symbol(
            self.category(),
            self.kana,
            self.variant,
            self.greek,
            &key,
            event.modifiers.shift,
        )
    }

    /// 希腊字母里 `;` / `'` 是重音 / 隔音状态开关；命中返回 `true`。
    pub(super) fn greek_toggle(&mut self, event: &KeyEvent) -> bool {
        if self.category() != SymbolCategory::Greek {
            return false;
        }
        match event.virtual_key {
            0xBA => {
                self.greek.accent = !self.greek.accent;
                true
            }
            0xDE => {
                self.greek.diaeresis = !self.greek.diaeresis;
                true
            }
            _ => false,
        }
    }
}

/// 单独的修饰键按下（Shift / Ctrl / Alt / Win），不改变模式里的「刚进裸 u」状态。
fn is_modifier_key(virtual_key: u32) -> bool {
    matches!(virtual_key, 0x10 | 0x11 | 0x12 | 0x5B | 0x5C | 0xA0..=0xA5)
}

/// 按部件读音 / 笔顺 / 混输查字，候选正文是字，读音用 `display` 拼在空格后。
fn chaizi_candidates(body: &str) -> Vec<Candidate> {
    cloudime_core::chaizi::lookup(body, CHAIZI_LIMIT)
        .into_iter()
        .map(|hit| {
            let text = hit.ch.to_string();
            let reading = (!hit.reading.is_empty()).then(|| hit.reading.to_owned());
            let display = reading.as_ref().map(|reading| format!("{text} {reading}"));
            Candidate {
                text,
                display,
                kind: CandidateKind::Shortcut,
                syllables: Vec::new(),
                reading,
                auxiliary: None,
                auxiliary_typed: None,
                syllable_correction: None,
            }
        })
        .collect()
}

/// Unicode 码点：只出单个候选，`display` 带 `U+XXXX` 提示。
fn unicode_candidates(body: &str) -> Vec<Candidate> {
    cloudime_core::shortcut::unicode_code_point(body)
        .map(|ch| {
            let text = ch.to_string();
            let hint = format!("U+{:04X}", ch as u32);
            Candidate {
                text,
                display: Some(format!("{ch} {hint}")),
                kind: CandidateKind::Shortcut,
                syllables: Vec::new(),
                reading: Some(hint),
                auxiliary: None,
                auxiliary_typed: None,
                syllable_correction: None,
            }
        })
        .into_iter()
        .collect()
}

/// 虚拟键码 → 四排键盘里的键帽字符（字母用大写）。
fn key_label(virtual_key: u32) -> Option<String> {
    let key = match virtual_key {
        0x30..=0x39 | 0x41..=0x5A => char::from_u32(virtual_key)?,
        0xBD => '-',
        0xBB => '=',
        0xDB => '[',
        0xDD => ']',
        0xBA => ';',
        0xDE => '\'',
        0xBC => ',',
        0xBE => '.',
        0xBF => '/',
        _ => return None,
    };
    Some(key.to_ascii_uppercase().to_string())
}

impl Router {
    /// 退出 u 模式：清掉引擎里的模式前缀和候选窗口辅助状态。
    fn exit_u_mode(&mut self) {
        self.u_mode = None;
        self.engine.set_panel_mode(false);
        self.candidates.set_symbol_aux(None);
        self.engine.clear();
    }

    /// 全拼直接按 u / 非全拼 Ctrl+Alt+U：从空组句进 u 模式。
    pub(super) fn enter_u_mode(&mut self) {
        if self.composing() {
            return;
        }
        // 形码 / 双拼里 `u` 也是正常按键：告诉引擎「这一串按拼音查」，否则 `push('u')` 会被当成
        // 五笔编码 `u`（候选出「水 / 氵」这类字根）或双拼音节。
        self.engine.set_panel_mode(true);
        self.engine.push('u');
        self.u_mode = Some(UMode {
            // 支持混输时先进字母输入；不支持混输直接进符号输入。
            kind: if self.mixture_enabled() {
                UModeKind::Letter
            } else {
                UModeKind::Symbol
            },
            fresh_prefix: true,
            ..UMode::default()
        });
        self.highlight = 0;
        self.update_u_aux();
        self.sync_panel_auxiliary();
    }

    /// `Ctrl+Alt+U`：全拼、非全拼都进 u 模式。
    pub(super) fn u_mode_hotkey(&mut self, event: &KeyEvent) -> Option<Effect> {
        if self.composing()
            || event.modifiers.english_mode
            || !event.modifiers.ctrl
            || !event.modifiers.alt
            || event.modifiers.win
            || event.modifiers.shift
            || event.modifiers.menu
            || event.virtual_key != u32::from(b'U')
        {
            return None;
        }
        self.enter_u_mode();
        Some(Effect::Changed(None))
    }

    /// `Ctrl+Alt+V`：全拼 / 非全拼都从空组句进 v 模式。
    pub(super) fn v_mode_hotkey(&mut self, event: &KeyEvent) -> Option<Effect> {
        if self.composing()
            || event.modifiers.english_mode
            || !event.modifiers.ctrl
            || !event.modifiers.alt
            || event.modifiers.win
            || event.modifiers.shift
            || event.modifiers.menu
            || event.virtual_key != u32::from(b'V')
        {
            return None;
        }
        self.engine.start_expression();
        self.sync_panel_auxiliary();
        Some(Effect::Changed(None))
    }

    /// 字母输入状态的按键：Esc 退出；裸 `u` 时 `@` / `#` 进拆字 / 码点，Space 切符号，Tab 起特殊字符；
    /// 其余交给普通流程。
    pub(super) fn u_mode_letter_key(&mut self, event: &KeyEvent) -> Option<Effect> {
        let mut u = self.u_mode.clone()?;
        if event.virtual_key == 0x1B {
            self.exit_u_mode();
            return Some(Effect::Changed(None));
        }
        // 只有拼音串还停在模式前缀 `u` 时，紧跟的 `@` / `#` 才切拆字 / 码点输入。
        if !event.modifiers.has_command_key()
            && self.engine.composition().text() == "u"
            && let Some(c) = event.character
        {
            match c {
                '@' => {
                    u.enter_input(UModeKind::Chaizi);
                    self.u_mode = Some(u);
                    self.update_u_aux();
                    return Some(Effect::Changed(None));
                }
                '#' => {
                    u.enter_input(UModeKind::Unicode);
                    self.u_mode = Some(u);
                    self.update_u_aux();
                    return Some(Effect::Changed(None));
                }
                _ => {}
            }
        }
        // 只有拼音串还停在模式前缀 `u` 时，Space 才是「切符号输入」；
        // 一旦打出别的字母（undo / un…），Space 回到普通选词 / 整段上屏。
        if event.virtual_key == 0x20
            && self.mixture_enabled()
            && self.engine.composition().text() == "u"
        {
            u.kind = UModeKind::Symbol;
            u.fresh_prefix = false;
            self.u_mode = Some(u);
            self.update_u_aux();
            return Some(Effect::Changed(None));
        }
        // 同样只在裸 `u` 时：Tab 起特殊字符输入器（候选窗的提示行里写着），同时退出 u 模式、
        // 清掉组句，让候选窗口随空帧一起收掉（否则特殊字符窗口会和候选窗叠在一起）。
        if event.virtual_key == 0x09 && self.engine.composition().text() == "u" {
            self.candidates.open_special_symbols();
            self.exit_u_mode();
            return Some(Effect::Changed(None));
        }
        None
    }

    /// u 模式非字母态的按键入口。返回 `Effect`；不在 u 模式时调用方不会走到这里。
    pub(super) fn u_mode_key(&mut self, event: &KeyEvent) -> Effect {
        let Some(mut u) = self.u_mode.clone() else {
            return Effect::Passthrough;
        };
        if event.virtual_key == 0x1B {
            // Esc：关符号窗口 / 拆字 / 码点输入，整段 u 模式作废。
            self.exit_u_mode();
            return Effect::Changed(None);
        }
        if event.modifiers.has_command_key() {
            return Effect::Passthrough;
        }
        // 无混输时裸 `u` 直接进符号态，也要让紧跟的 `@` / `#` 能切模式。
        if self.engine.composition().text() == "u"
            && u.fresh_prefix
            && let Some(c) = event.character
        {
            match c {
                '@' => {
                    u.enter_input(UModeKind::Chaizi);
                    self.u_mode = Some(u);
                    self.update_u_aux();
                    return Effect::Changed(None);
                }
                '#' => {
                    u.enter_input(UModeKind::Unicode);
                    self.u_mode = Some(u);
                    self.update_u_aux();
                    return Effect::Changed(None);
                }
                _ => {}
            }
        }
        // 单独按 Shift 准备打 `@` 不算「用过了符号模式」，否则无混输时 `Shift + 2` 进不了拆字。
        if !is_modifier_key(event.virtual_key) {
            u.fresh_prefix = false;
        }
        match u.kind {
            UModeKind::Symbol => self.u_mode_symbol_key(u, event),
            UModeKind::Chaizi | UModeKind::Unicode => self.u_mode_input_key(u, event),
            UModeKind::Letter => {
                self.u_mode = Some(u);
                Effect::Passthrough
            }
        }
    }

    /// 符号输入态的按键。
    fn u_mode_symbol_key(&mut self, mut u: UMode, event: &KeyEvent) -> Effect {
        if event.virtual_key == 0x08 {
            // Backspace 删光标前一个字，但不能把拼音串里的 `u` 删掉——否则 TSF 结束组句，
            // 符号窗口跟着关。用 delete_before 让 DLL 删，Server 这边保留 u 模式与符号窗。
            self.u_mode = Some(u);
            self.delete_before = 1;
            return Effect::Changed(None);
        }
        if event.virtual_key == 0x2E {
            // Delete 也不能落进 TSF 把组句收掉；通过 delete_after 删光标后字符。
            self.u_mode = Some(u);
            self.delete_after = 1;
            return Effect::Changed(None);
        }
        if event.virtual_key == 0x20 {
            // 支持混输时 Space 切回字母输入；没有混输时仍只吞键。
            if self.mixture_enabled() {
                u.kind = UModeKind::Letter;
                self.u_mode = Some(u);
                self.update_u_aux();
                return Effect::Changed(None);
            }
            return Effect::Navigated;
        }
        if event.virtual_key == 0x09 {
            u.tab();
            self.u_mode = Some(u);
            self.update_u_aux();
            return Effect::Navigated;
        }
        let vertical = self.config.layout == LayoutMode::Vertical;
        // 反向竖排时候选从下往上排，UP / DOWN 跟着翻一下（和普通候选导航同一套判断）。
        let reversed = vertical && self.reversed_vertical();
        let direction = match event.virtual_key {
            0x26 if vertical => Some(if reversed { 1 } else { -1 }),
            0x28 if vertical => Some(if reversed { -1 } else { 1 }),
            0x25 if !vertical => Some(-1),
            0x27 if !vertical => Some(1),
            _ => None,
        };
        if let Some(delta) = direction {
            u.move_category(delta);
            let category = u.category_index();
            self.u_mode = Some(u);
            self.highlight = category;
            self.update_u_aux();
            return Effect::Navigated;
        }
        if u.greek_toggle(event) {
            self.u_mode = Some(u);
            self.update_u_aux();
            return Effect::Navigated;
        }
        if let Some(symbol) = u.symbol(event) {
            // 上屏一个符号，但保留 u 模式与符号窗口。
            self.u_mode = Some(u);
            return Effect::Changed(Some(symbol.to_owned()));
        }
        // 其它键（回车 / 功能键等）：u 模式里一律吞掉，别漏进应用。
        Effect::Navigated
    }

    /// `u@` 拆字与 `u#` 码点的按键：编辑查询串、选字、分页。
    fn u_mode_input_key(&mut self, mut u: UMode, event: &KeyEvent) -> Effect {
        let kind = u.kind();
        match event.virtual_key {
            0x08 => {
                if !u.pop_input() {
                    let base = if self.mixture_enabled() {
                        UModeKind::Letter
                    } else {
                        UModeKind::Symbol
                    };
                    u.reset_to_base(base);
                }
                self.u_mode = Some(u);
                self.update_u_aux();
                return Effect::Changed(None);
            }
            0x0D | 0x20 => {
                return match self.commit_index(self.highlight) {
                    Some(text) => Effect::Changed(Some(text)),
                    None => Effect::Navigated,
                };
            }
            0x26 | 0x25 => {
                self.move_highlight(-1);
                return Effect::Navigated;
            }
            0x28 | 0x27 => {
                self.move_highlight(1);
                return Effect::Navigated;
            }
            0x21 | 0xBD => {
                self.page(-1);
                return Effect::Navigated;
            }
            0x22 | 0xBB => {
                self.page(1);
                return Effect::Navigated;
            }
            _ => {}
        }
        // 拆字模式里数字选当前页候选；码点模式里数字是查询串的一部分，走下面的 push_input。
        if kind == UModeKind::Chaizi
            && let Some(digit) = super::key::codes::digit(event)
            && let Some(index) = self.slot_index(digit)
            && self.layout_candidate(index).is_some()
        {
            return match self.commit_index(index) {
                Some(text) => Effect::Changed(Some(text)),
                None => Effect::Navigated,
            };
        }
        let Some(c) = event.character.filter(|c| !c.is_control()) else {
            return Effect::Navigated;
        };
        if u.push_input(c) {
            self.u_mode = Some(u);
            Effect::Changed(None)
        } else {
            Effect::Navigated
        }
    }

    /// 符号窗口是否应显示「可输入英文单词」提示。
    pub(super) fn mixture_enabled(&self) -> bool {
        if self.engine.shuangpin().is_some() {
            self.engine.shuangpin_mixture_input()
        } else {
            self.engine.mixture_input()
        }
    }

    pub(super) fn update_u_aux(&mut self) {
        let layout = self
            .u_mode
            .as_ref()
            .filter(|u| u.is_symbol())
            .map(|u| u.symbol_layout(&self.config.symbol_font, &self.config.japanese_font));
        // 特殊候选窗口把键位映射并进同一扇窗画了，Server 就不要再摆自己的辅助窗口。
        let layout = if self.focused_in_process() {
            None
        } else {
            layout
        };
        self.candidates.set_symbol_aux(layout);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(vk: u32, c: char, shift: bool) -> KeyEvent {
        KeyEvent::new(
            vk,
            Some(c),
            cloudime_platform::protocol::KeyModifiers {
                shift,
                ..Default::default()
            },
        )
    }

    #[test]
    fn the_symbol_window_has_four_keyboard_rows() {
        let layout = UMode::default().layout();
        assert_eq!(layout.rows.len(), 4);
        assert_eq!(layout.rows[0].len(), 12);
        assert_eq!(layout.rows[1].len(), 12);
        assert_eq!(layout.rows[2].len(), 11);
        assert_eq!(layout.rows[3].len(), 10);
        assert!(layout.zero_initials.is_empty());
        assert!(layout.symbol);
    }

    #[test]
    fn kana_tab_toggles_and_shows_the_footer_hint() {
        let mut mode = UMode::default();
        mode.set_category(4);
        assert_eq!(mode.category(), SymbolCategory::Kana);
        assert!(mode.layout().footer.is_some());
        mode.tab();
        assert_eq!(mode.kana, Kana::Katakana);
        mode.tab();
        assert_eq!(mode.kana, Kana::Hiragana);
    }

    #[test]
    fn candidates_are_the_six_fixed_categories() {
        let labels: Vec<String> = UMode::default()
            .candidates()
            .into_iter()
            .map(|candidate| candidate.text)
            .collect();
        assert_eq!(labels.len(), 6);
        assert_eq!(labels[0], "常用符号");
        assert!(labels[5].contains("制表符"));
    }

    #[test]
    fn normal_and_shift_symbols_come_from_the_tables() {
        let mode = UMode::default();
        assert_eq!(mode.symbol(&key(0x31, '1', false)), Some("〈"));
        assert_eq!(mode.symbol(&key(0x31, '!', true)), None, "常用符号没有上档");

        let mut number = UMode::default();
        number.set_category(1);
        assert_eq!(number.symbol(&key(0xBD, '-', false)), Some("₋"));
        assert_eq!(number.symbol(&key(0xBD, '_', true)), Some("⁻"));

        let mut cyrillic = UMode::default();
        cyrillic.set_category(3);
        assert_eq!(cyrillic.symbol(&key(0xBF, '/', false)), Some("ё"));
        assert_eq!(cyrillic.symbol(&key(0xBF, '?', true)), Some("Ё"));
    }

    #[test]
    fn greek_accent_and_diaeresis_states_are_toggled_by_semicolon_and_quote() {
        let mut mode = UMode::default();
        mode.set_category(2);
        assert_eq!(mode.symbol(&key(0x45, 'e', false)), Some("ε"));
        assert_eq!(mode.symbol(&key(0xBA, ';', false)), Some("【重音】"));
        assert_eq!(mode.symbol(&key(0xDE, '\'', false)), Some("【隔音】"));

        assert!(mode.greek_toggle(&key(0xBA, ';', false)));
        assert_eq!(mode.symbol(&key(0x45, 'e', false)), Some("έ"));
        assert_eq!(
            mode.symbol(&key(0x51, 'q', false)),
            None,
            "重音态只允许指定键"
        );

        assert!(mode.greek_toggle(&key(0xDE, '\'', false)));
        assert_eq!(mode.symbol(&key(0x49, 'i', false)), Some("ΐ"));
        assert_eq!(mode.symbol(&key(0x59, 'y', false)), Some("ΰ"));
    }

    #[test]
    fn kana_uses_the_new_layout_and_katakana_matches_it() {
        let mut mode = UMode::default();
        mode.set_category(4);
        assert_eq!(mode.symbol(&key(0x51, 'q', false)), Some("あ"));
        assert_eq!(mode.symbol(&key(0x51, 'Q', true)), Some("ぁ"));
        assert_eq!(mode.symbol(&key(0x59, 'y', false)), Some("た"));
        assert_eq!(mode.symbol(&key(0x59, 'Y', true)), Some("ま"));
        assert_eq!(mode.symbol(&key(0xBA, ';', false)), Some("の"));
        assert_eq!(mode.symbol(&key(0xBA, ':', true)), Some("を"));
        mode.tab();
        assert_eq!(mode.symbol(&key(0x51, 'q', false)), Some("ア"));
        assert_eq!(mode.symbol(&key(0x51, 'Q', true)), Some("ァ"));
    }

    #[test]
    fn tab_arrow_has_the_tab_footer_hint() {
        let mut mode = UMode::default();
        mode.set_category(5);
        assert_eq!(
            mode.layout().footer.as_deref(),
            Some("按下Tab切换\n制表符/箭头")
        );
    }

    #[test]
    fn kana_footer_splits_the_tab_hint() {
        let mut mode = UMode::default();
        mode.set_category(4);
        assert_eq!(
            mode.layout().footer.as_deref(),
            Some("按下Tab切换\n平假名/片假名")
        );
    }

    #[test]
    fn cyrillic_has_the_slash_footer_hint() {
        let mut mode = UMode::default();
        mode.set_category(3);
        assert_eq!(mode.layout().footer.as_deref(), Some("Ё/ё 在前斜杠键"));
    }
}
