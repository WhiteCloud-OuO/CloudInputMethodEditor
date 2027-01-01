//! 按键怎么作用到 Engine / 高亮上。

use cloudime_core::shape::ShapeCombine;
use cloudime_core::{CandidateKind, char_width, shortcut};
use cloudime_platform::LayoutMode;
use cloudime_platform::input_schemes::KeyMapReference;
use cloudime_platform::pairwise_completion;
use cloudime_platform::protocol::KeyEvent;

use super::{Effect, codes, with_prefix};
use crate::dispatch::Router;
use crate::dispatch::translate::TranslateAction;

/// 成对补全里右半边对应键盘上的哪个键：`）` → `)`、`”` → `"`；本来就是半角（或没有对应）的原样返回。
pub(super) fn keyboard_close(close: char) -> char {
    match close {
        '”' => '"',
        '’' => '\'',
        other => char::from_u32(u32::from(other).wrapping_sub(0xFEE0))
            .filter(|half| half.is_ascii_graphic())
            .unwrap_or(other),
    }
}

/// 组句里敲这个键要「先把高亮候选上屏、再上屏这个标点」：可打印 ASCII 标点。
///
/// `-` / `=` 是固定的翻页键（[`codes::page_key`] 在前面先处理掉），`_` / `+` 是它们上档的键、
/// 也是标识符里常见的字符，沿用原来的英文直输段；`'` 是拼音的分隔符（`xi'an`），不能抢；
/// `` ` `` 留给「轮换英文候选大小写」（见 [`Router::apply_printable`]），没英文候选时才进直输段；
/// `[` / `]` 是挪拼音光标的键（见 [`Router::apply_printable`]），也先被拦掉。
fn is_commit_punctuation(c: char) -> bool {
    c.is_ascii_punctuation() && !matches!(c, '\'' | '-' | '=' | '_' | '+' | '`' | '[' | ']')
}

/// `Shift + 反引号`（不带 Ctrl / Alt / Win）：发音那一键。
fn is_speak_key(event: &KeyEvent) -> bool {
    let modifiers = event.modifiers;
    modifiers.shift
        && !modifiers.ctrl
        && !modifiers.alt
        && !modifiers.win
        && !modifiers.menu
        && event.virtual_key == codes::BACKQUOTE
}

/// 这一键是不是**输入法自己占用的组合键**（清单里声明这些组合的脚本判无效，Server 也不派发给脚本）。
///
/// 具体清单在 [`cloudime_script::is_reserved_combination`]（与清单解析共用同一份规则）：
/// `Ctrl + 数字`（主键盘 / 小键盘）、`Ctrl + Enter`、`Ctrl + 反引号`、`Shift + 反引号`、
/// `Ctrl + Alt + Space`、`Ctrl + Alt + ,` / `.`，以及**预留给 v/u/i 模式**的
/// `Ctrl + Alt + V` / `U` / `I`（2026-10-17 起）。
pub(crate) fn reserved_combo(event: &KeyEvent) -> bool {
    cloudime_script::is_reserved_combination(event.modifiers.mask() as u8, event.virtual_key)
}

/// 声笔的声母集合（不含 aeuio 五个笔画元音）。
fn is_shape_initials(c: char) -> bool {
    matches!(
        c,
        'b' | 'p'
            | 'm'
            | 'f'
            | 'd'
            | 't'
            | 'n'
            | 'l'
            | 'g'
            | 'k'
            | 'h'
            | 'j'
            | 'q'
            | 'x'
            | 'z'
            | 'c'
            | 's'
            | 'r'
            | 'y'
            | 'w'
            | 'v'
    )
}

/// 声笔的笔画元音。
fn is_shape_vowel(c: char) -> bool {
    matches!(c, 'a' | 'e' | 'i' | 'o' | 'u')
}

impl Router {
    /// 功能键靠键码，其余靠字符。带 Ctrl / Alt / Win 的键归应用。
    /// 表达式计算面板里按回车要上屏的文本：`算式=结果`（`5*6` → `5*6=30`）。
    /// 不在面板里、或者算式算不出来（含空算式）返回 `None` —— 调用方退回「原样上屏」。
    fn calculator_expression(&self) -> Option<String> {
        if !self.engine.calculator() {
            return None;
        }
        let text = self.engine.composition().text();
        let body = text.strip_prefix(shortcut::EXPRESSION_PREFIX)?;
        let result = shortcut::evaluate(body)?;
        Some(format!("{body}={result}"))
    }

    /// u / i / v 面板开着时把「键位映射参考」收起，退出后恢复用户配置。
    pub(crate) fn sync_panel_auxiliary(&mut self) {
        // 全拼没有键位映射参考（配置里恒为 `Off`），不用为面板动它。
        if self.config.full_pinyin {
            return;
        }
        let panel = self.u_mode.is_some() || self.i_mode || self.engine.forced_expression();
        if panel == self.key_map_suppressed {
            return;
        }
        self.key_map_suppressed = panel;
        let mode = if panel {
            cloudime_platform::input_schemes::KeyMapReference::Off
        } else {
            self.config.key_map_reference
        };
        self.candidates.set_auxiliary_mode(mode);
    }

    /// 表达式模式里 Shift + 数字打的是 `^ * ( )`，进算式。
    pub(crate) fn apply_key(&mut self, event: &KeyEvent) -> Effect {
        // u / i 模式都以「引擎按拼音或英文查」为前提：模式已经不在（Esc、上屏、换方案……）
        // 却还留着这个标志时，五笔 / 双拼的按键会被错当成拼音，这里兜一下。
        if self.u_mode.is_none() && !self.i_mode && self.engine.panel_mode() {
            self.engine.set_panel_mode(false);
        }
        // u / i / v 面板里不显示「键位映射参考」（字根面板）：进入时收起，退出后恢复用户配置。
        self.sync_panel_auxiliary();
        // 候选窗口显示时的 Menu 辅助快捷键：快速定位 / 快速以词定字。不适用模式里也由它吃掉按键，
        // 免得 Menu 已被 TSF 吞掉后字母 / 数字漏进应用。
        if event.modifiers.menu && event.modifiers.is_menu_only() {
            return self.apply_menu_shortcut(event);
        }
        // 以词定字模式：除 Ctrl + / 与 Esc 外由它接管全部按键，候选窗保持显示。
        if self.word_locate.is_some() {
            return self.word_locate_key(event);
        }
        // 多释义选择中（Ctrl + 反引号之后）：只有数字与 Esc 有效，别的键一律吃掉、拼音串不动
        if self.translate.choices().is_some() {
            return self.apply_choice_key(event);
        }
        if let Some(effect) = self.character_input_key(event) {
            return effect;
        }
        // 成对补全：上一键补上的右半边，紧接着又敲了一次就跳过去（不再插一个）。别的键也会把它作废。
        if let Some(close) = self.pending_close.take()
            && event.character == Some(close)
            && !self.composing()
            && !event.modifiers.has_command_key()
        {
            self.caret_shift = 1;
            return Effect::Changed(None);
        }
        if let Some(effect) = self.v_mode_hotkey(event) {
            return effect;
        }
        if let Some(effect) = self.u_mode_hotkey(event) {
            return effect;
        }
        if let Some(effect) = self.i_mode_hotkey(event) {
            return effect;
        }
        if self.i_mode
            && let Some(effect) = self.i_mode_key(event)
        {
            return effect;
        }
        if let Some(u_mode) = self.u_mode.as_ref() {
            if !u_mode.is_letter() {
                return self.u_mode_key(event);
            }
            if let Some(effect) = self.u_mode_letter_key(event) {
                return effect;
            }
        }
        if let Some(effect) = self.ctrl_digit(event) {
            return effect;
        }
        if let Some(effect) = self.ctrl_enter(event) {
            return effect;
        }
        if let Some(effect) = self.ctrl_translate(event) {
            return effect;
        }
        if let Some(effect) = self.key_map_reference(event) {
            return effect;
        }
        if let Some(effect) = self.shift_backquote(event) {
            return effect;
        }
        if let Some(effect) = self.word_locate_toggle(event) {
            return effect;
        }
        if event.modifiers.has_command_key() {
            return Effect::Passthrough;
        }
        let Some(c) = event.character.filter(|c| !c.is_control()) else {
            return self.apply_function_key(event);
        };
        let english = event.modifiers.english_mode;
        if english {
            self.apply_english(c, event)
        } else {
            self.apply_chinese(c, event)
        }
    }

    /// 当前方案是否支持逐字输入模式：拼音都支持；形码只支持五笔这类固定 4 码的静态表。
    pub(crate) fn character_input_supported(&self) -> bool {
        self.config.character_input
            && self
                .engine
                .shape()
                .is_none_or(|table| table.supports_character_input())
    }

    /// 主键盘 `/`：组句里切换逐字输入模式。模式本身由 Engine 记着，下次查询就只出单字。
    /// 只认主键盘的 VK_OEM_2 + 裸键；小键盘除号与带修饰键的组合不算。
    fn character_input_key(&mut self, event: &KeyEvent) -> Option<Effect> {
        let slash = event.virtual_key == codes::SLASH
            && event.character == Some('/')
            && !event.modifiers.has_command_key()
            && !event.modifiers.shift;
        if !slash
            || event.modifiers.english_mode
            || !self.composing()
            || !self.character_input_supported()
        {
            return None;
        }
        let on = !self.engine.character_input();
        self.engine.set_character_input(on);
        tracing::info!(on, "切换逐字输入模式");
        // 正在组句时立刻按新模式重查一遍（`Changed` 会触发 `recompose`）；没组句就是空操作。
        Some(Effect::Changed(None))
    }

    /// Ctrl + 候选数字：用户短语直接上屏（短语没有可杀的学习）；其余中文 / 英文候选「杀掉」——
    /// 自造词从用户词库整个删掉（下次不再出），词库已有的词清掉对它的用户学习（选择次数、同输入串选择、
    /// 个人 n-gram 里与它相关的转移），权重回到词库原始词频；然后由调用方重排。
    /// 没这一格、或这一格既不是短语也不是中文 / 英文候选时返回 `None`，这一键照常交还应用。
    /// 展开「更多候选项」时候选上没有序号、数字键改成跳页，这里不再杀词。
    fn ctrl_digit(&mut self, event: &KeyEvent) -> Option<Effect> {
        let modifiers = event.modifiers;
        if !modifiers.ctrl || modifiers.alt || modifiers.win || modifiers.menu || !self.composing()
        {
            return None;
        }
        if self.show_more {
            return None;
        }
        let digit = codes::digit_virtual_key(event.virtual_key)?;
        let index = self.slot_index(digit)?;
        let candidate = self.layout_candidate(index)?;
        if self
            .engine
            .shape()
            .is_some_and(|table| table.digits_as_code())
        {
            // 声笔输入这类把数字作为编码键的固定码表：普通数字键进编码，Ctrl+数字负责选候选上屏。
            // 它们没有杀词语义，这里和直接按候选序号走同一条上屏路径。
            return Some(Effect::Changed(self.commit_index(index)));
        }
        if candidate.kind == CandidateKind::Custom {
            // 短语原样上屏，与敲它的序号一样
            return Some(Effect::Changed(self.engine.commit(&candidate)));
        }
        if candidate.kind == CandidateKind::Sentence {
            // 整句：先记一次（记够两次收进用户自造词库），再照常上屏
            let learned = self.engine.remember_sentence(&candidate);
            tracing::debug!(text = %candidate.text, learned, "Ctrl+数字 上屏整句候选");
            let commit = self.engine.commit(&candidate);
            return Some(Effect::Changed(
                commit.map(|text| self.apply_candidate_spacing(&candidate, text)),
            ));
        }
        if !matches!(
            candidate.kind,
            CandidateKind::Chinese | CandidateKind::English
        ) {
            return None;
        }
        let forgotten = self.engine.forget(&candidate);
        tracing::debug!(text = %candidate.text, ?forgotten, "杀词");
        self.notice = Some(kill_notice(
            &candidate.text,
            forgotten.user_word,
            forgotten.learning,
        ));
        Some(Effect::Changed(None))
    }

    /// Ctrl + 回车：原样上屏当前字母串（去掉手敲的 `'`），并记一次；同一串记够两次收进自造词库（英文）。
    /// 没在组句、或不是纯 Ctrl+回车时返回 `None`（交还应用）。
    fn ctrl_enter(&mut self, event: &KeyEvent) -> Option<Effect> {
        let modifiers = event.modifiers;
        if !modifiers.ctrl
            || modifiers.alt
            || modifiers.win
            || modifiers.menu
            || event.virtual_key != codes::RETURN
            || !self.composing()
        {
            return None;
        }
        let text = self.engine.take_raw_english();
        Some(Effect::Changed(Some(self.apply_text_spacing(text))))
    }

    /// `Ctrl + 反引号`：上屏高亮候选的译文（本地词典的翻译 Tip）。有多条释义就先让用户挑一条
    /// （自绘帧换成释义列表，数字键选、Esc 退出）；没有译文时也吃掉这一键，免得反引号漏进应用。
    fn ctrl_translate(&mut self, event: &KeyEvent) -> Option<Effect> {
        let modifiers = event.modifiers;
        if !modifiers.ctrl
            || modifiers.alt
            || modifiers.win
            || modifiers.menu
            || event.virtual_key != codes::BACKQUOTE
            || !self.composing()
        {
            return None;
        }
        Some(match self.translate_action(self.highlight) {
            TranslateAction::Commit(text) => Effect::Changed(text),
            TranslateAction::Choosing | TranslateAction::Nothing => Effect::Navigated,
        })
    }

    /// 「键位映射参考」的组合键（`use_input_scheme.cfg` 的 `key_map_hotkey`，设置页选）：
    /// 只在**显示方式选了「按下组合键时」**、**在组句里**、且这一拍按的正是那套修饰键 + 那个功能键时有效 ——
    /// 精确匹配（多按一个 Ctrl / Alt / Shift 都不算），见 `KeyModifiers::mask`。
    /// 带 Ctrl 的组合键只有组句时才会由 DLL 送上来（见 tsf 的 `would_eat`）；`Ctrl+Alt` / `Alt+Shift`
    /// 那两套则由 DLL 按 `InputSettings::key_map_modifiers` 专程送这一个键。
    fn key_map_reference(&mut self, event: &KeyEvent) -> Option<Effect> {
        if !self.is_key_map_hotkey(event) {
            return None;
        }
        self.candidates.auxiliary_toggle();
        tracing::info!(
            hotkey = %self.config.key_map_hotkey.value(),
            "组合键：开关「键位映射参考」（辅助窗口）"
        );
        Some(Effect::Changed(None))
    }

    /// 这一键是不是「键位映射参考」的组合键（只判断，不执行开关）：
    /// 它是输入法自己的组合键，**不给脚本**（`handle_key` 派发脚本之前先看它）。
    pub(crate) fn is_key_map_hotkey(&self, event: &KeyEvent) -> bool {
        let hotkey = self.config.key_map_hotkey;
        self.config.key_map_reference == KeyMapReference::Hotkey
            && self.composing()
            && event.virtual_key == hotkey.key.virtual_key()
            && event.modifiers.mask() == hotkey.modifiers.mask()
    }

    /// `Shift + 反引号`：念高亮候选的译文（系统语音，异步）。只有**一条**释义就念它；
    /// 多条释义要先进选择界面（`Ctrl + 反引号`），进去之后这一键念高亮那条；没有译文就什么也不做。
    ///
    /// 开着翻译 Tip 且正在组句时这一键一律吃掉（不然 `~` 会漏进组句）；没在组句、或关掉翻译 Tip 时
    /// 不认它，照旧打 `~`。
    fn shift_backquote(&mut self, event: &KeyEvent) -> Option<Effect> {
        if !self.config.translate_enabled || !self.composing() || !is_speak_key(event) {
            return None;
        }
        self.speak();
        Some(Effect::Navigated)
    }

    /// 多释义选择中的按键：方向键挪高亮、空格选高亮那条上屏、数字直接选第几条、Esc 退出，
    /// `Shift + 反引号` 念高亮那条释义，别的键一律吃掉（拼音串不动）。
    ///
    /// 这一屏只是一列（竖排）或一行（横排），所以四个方向都当「上一条 / 下一条」：上下是列表
    /// 本身的方向，左右在候选窗本来是挪拼音光标，这里没有光标可挪。
    fn apply_choice_key(&mut self, event: &KeyEvent) -> Effect {
        if event.virtual_key == codes::ESCAPE {
            self.translate.end_choices();
            return Effect::Navigated;
        }
        if event.modifiers.has_command_key() {
            return Effect::Navigated;
        }
        if is_speak_key(event) {
            self.speak();
            return Effect::Navigated;
        }
        match event.virtual_key {
            codes::UP | codes::LEFT => {
                // 反向竖排时这条列表是从下往上，UP 变成「下一条」。
                let delta = if event.virtual_key == codes::UP && self.reversed_vertical() {
                    1
                } else {
                    -1
                };
                self.translate.move_choice_highlight(delta);
                return Effect::Navigated;
            }
            codes::DOWN | codes::RIGHT => {
                let delta = if event.virtual_key == codes::DOWN && self.reversed_vertical() {
                    -1
                } else {
                    1
                };
                self.translate.move_choice_highlight(delta);
                return Effect::Navigated;
            }
            // 空格 = 选高亮那条，与鼠标单击同一条路。进选择界面时高亮落在第 1 条上，
            // 所以不看一眼直接空格就是选第一条，与候选窗里「空格选高亮候选」的手感一致。
            codes::SPACE => {
                let highlight = self
                    .translate
                    .choices()
                    .map_or(0, |choices| choices.highlight);
                return self.commit_sense_at(highlight);
            }
            _ => {}
        }
        let Some(digit) = codes::digit(event) else {
            return Effect::Navigated;
        };
        self.commit_sense_at(digit - 1)
    }

    /// 上屏选择界面里第 `index` 条释义；没这一条（或只并进组句）就重画一遍。
    fn commit_sense_at(&mut self, index: usize) -> Effect {
        match self.choose_sense(index) {
            Some(text) => Effect::Changed(Some(text)),
            None => Effect::Navigated,
        }
    }

    /// 退格 / Esc / 回车 / Tab / 方向键；没在组句时都交还应用。
    fn apply_function_key(&mut self, event: &KeyEvent) -> Effect {
        if !self.composing() {
            // 回车交给应用：文本流里是一个段落边界
            if event.virtual_key == codes::RETURN {
                self.engine.note_passthrough('\n');
            }
            return Effect::Passthrough;
        }
        match event.virtual_key {
            codes::BACK => {
                self.engine.backspace();
                Effect::Changed(None)
            }
            codes::ESCAPE => {
                // 表达式计算面板里 Esc = 退出表达式计算（回到 V 模式，不清空组句）
                if self.engine.calculator() {
                    self.engine.set_calculator(false);
                } else {
                    self.engine.clear();
                }
                Effect::Changed(None)
            }
            // Insert / Shift+Enter：已选的中文上屏，还没选的拼音丢掉（`云朵shurufa` → 上屏 `云朵`）
            codes::INSERT => Effect::Changed(self.engine.take_selected()),
            // 回车：表达式计算面板里算得出来就上屏「算式=结果」（`5*6` → `5*6=30`，算式里的 `v` 不算）；
            // 算不出来（或不在面板里）照旧把所敲内容原样上屏。
            // 逐字输入模式下先走「原样输出当前字母」：`dian'nao'cpu` 选完 电脑 后剩 `cpu`，
            // 回车输出 `c`、接着出 `pu` 的候选，再按输出 `p`；整段选完才交给应用。
            // 什么都没吃（只剩分隔符之类）才落回下面按原样上屏整串。
            codes::RETURN => {
                // Shift+Enter 与 Insert 同义：只上屏已经选中的部分，剩余拼音直接丢掉。
                if event.modifiers.shift {
                    return Effect::Changed(self.engine.take_selected());
                }
                if self.engine.character_input() {
                    let before = self.engine.composition().scope().to_owned();
                    if let Some(text) = self.engine.commit_literal_letter() {
                        return Effect::Changed(Some(self.apply_text_spacing(text)));
                    }
                    if self.engine.composition().scope() != before {
                        return Effect::Changed(None);
                    }
                }
                let expression = self.calculator_expression();
                let raw = self.engine.take_raw();
                let text = expression.unwrap_or(raw);
                Effect::Changed(Some(self.apply_text_spacing(text)))
            }
            // Tab：表达式模式里是「进 / 出表达式计算面板」；否则展开 / 收起「更多候选项」
            // （原来是翻页，Shift + Tab 上一页）。设置里关掉时这一键照样吃掉但什么也不做——
            // 组句还在，放行给应用会在拼音中间插一个制表符。
            codes::TAB => {
                // 形码组合变换：Tab / Shift+Tab 把当前编码切成两段 / 三段；
                // 切不出来才走「更多候选项」。
                if !self.engine.calculator()
                    && self.engine.shape().is_some()
                    && !self.engine.character_input()
                {
                    let separator = if event.modifiers.shift {
                        ShapeCombine::ShiftTab
                    } else {
                        ShapeCombine::Tab
                    };
                    if let Some(text) = self.engine.shape_combine(separator) {
                        return Effect::Changed(Some(text));
                    }
                }
                if self.engine.calculator() {
                    // 面板里再按 Tab：退出表达式计算，回到 V 模式（算式留着，可以再按 Tab 进来）
                    self.engine.set_calculator(false);
                    Effect::Changed(None)
                } else if self.engine.expression_mode() && self.engine.composition().text() == "v" {
                    // 拼音串只剩 `v` 时才进高级数学计算界面；已有算式时不抢 Tab。
                    self.engine.set_calculator(true);
                    Effect::Changed(None)
                } else {
                    if self.config.show_more_candidate_items {
                        self.toggle_show_more();
                    }
                    Effect::Navigated
                }
            }
            // 方向键（收起态）：沿着**列表方向**的那个轴挪高亮、另一个轴翻页
            // —— 竖排收起是「上下挪高亮、左右翻页」，横排收起是「左右挪高亮、上下翻页」。
            // 拼音光标在收起态也不再由方向键移，改用 `[` `]`（见 [`Self::apply_printable`]）。
            // 展开成网格后四个方向都挪高亮。
            // 反向竖排时列表方向是**从下往上**，上下键跟着翻一下（展开网格也一样）。
            codes::DOWN => {
                let reversed = self.reversed_vertical();
                if self.show_more {
                    self.move_highlight_in_grid(if reversed { -1 } else { 1 }, 0);
                } else if self.horizontal() {
                    self.page(1);
                } else {
                    self.move_highlight(if reversed { -1 } else { 1 });
                }
                Effect::Navigated
            }
            codes::UP => {
                let reversed = self.reversed_vertical();
                if self.show_more {
                    self.move_highlight_in_grid(if reversed { 1 } else { -1 }, 0);
                } else if self.horizontal() {
                    self.page(-1);
                } else {
                    self.move_highlight(if reversed { 1 } else { -1 });
                }
                Effect::Navigated
            }
            codes::NEXT => {
                self.page(1);
                Effect::Navigated
            }
            codes::PRIOR => {
                self.page(-1);
                Effect::Navigated
            }
            codes::LEFT => {
                if self.show_more {
                    self.move_highlight_in_grid(0, -1);
                } else if self.horizontal() {
                    self.move_highlight(-1);
                } else {
                    self.page(-1);
                }
                Effect::Navigated
            }
            codes::RIGHT => {
                if self.show_more {
                    self.move_highlight_in_grid(0, 1);
                } else if self.horizontal() {
                    self.move_highlight(1);
                } else {
                    self.page(1);
                }
                Effect::Navigated
            }
            codes::HOME => {
                self.engine.move_cursor_home();
                Effect::Changed(None)
            }
            codes::END => {
                self.engine.move_cursor_end();
                Effect::Changed(None)
            }
            // Delete：表达式计算面板里清空算式（结果跟着回 0）—— 面板留着，只把算式清空
            codes::DELETE if self.engine.calculator() => {
                self.engine.clear();
                self.engine.push(shortcut::EXPRESSION_PREFIX);
                Effect::Changed(None)
            }
            _ => Effect::Passthrough,
        }
    }

    /// 这一键是不是形码方案的编码字符（只处理非字母；字母仍走第五码 / 唯一上屏那条路）。
    ///
    /// 数字还要方案开了 `DigitsAsCode` 才算：五笔字符集里本来就没有数字，不受影响。
    fn shape_code_char(&self, c: char) -> bool {
        if c.is_ascii_alphabetic() {
            return false;
        }
        let Some(table) = self.engine.shape() else {
            return false;
        };
        if (c == ';' || c == '\'') && table.cangjie_quick() && !self.composing() {
            // 速成仓颉的 `;` / `'` 只在编码中作分隔符；组句前仍是普通标点。
            return false;
        }
        table.alphabet().accepts(c) && (!c.is_ascii_digit() || table.digits_as_code())
    }

    /// 中文模式：字母进拼音。Shift 敲的大写也收进缓冲区（Core 按小写匹配、原样上屏时还原大小写）；
    /// Caps Lock 亮着的字母仍然直通给应用（应用自己按大小写位插入；全角字符开着时由我们转全角）。
    /// 没在组句时的其他字符走全角标点与全角字符（组句中的标点仍进英文直输段）。
    fn apply_chinese(&mut self, c: char, event: &KeyEvent) -> Effect {
        // 五笔逐字输入模式：每个字按单字码逐字拼（最多 4 码位，满 4 码自动进入下一字）。
        // 字母直接进缓冲区、不走四码唯一 / 第五码顶字；`;` 是空码占位，`'` 手动结束当前字。
        if self.engine.character_input()
            && self.engine.shape().is_some()
            && !self.engine.expression_mode()
            && !self.engine.calculator()
            && (c.is_ascii_alphabetic() || c == ';' || c == '\'')
        {
            self.engine.push(c);
            return Effect::Changed(None);
        }
        // 全拼在组句开始前直接按 i 进 i 模式；双拼 / 形码靠 Ctrl+Alt+I。
        if !self.composing()
            && self.config.full_pinyin
            && c == 'i'
            && !event.modifiers.shift
            && !event.modifiers.caps
        {
            self.enter_i_mode();
            return Effect::Changed(None);
        }
        // 全拼在组句开始前直接按 u 进 u 模式；双拼 / 形码的 u 还要当拼音键，走 Ctrl+Alt+U。
        if !self.composing()
            && self.config.full_pinyin
            && c == 'u'
            && !event.modifiers.shift
            && !event.modifiers.caps
        {
            self.enter_u_mode();
            return Effect::Changed(None);
        }
        // 形码组合变换：`;` / `'` 能把当前编码切成两段，各取首选拼成一个词；
        // 切不出来就照常当编码键（声笔的字符集里有这两个键）。
        if self.composing()
            && self.engine.shape().is_some()
            && !self.engine.character_input()
            && let Some(separator) = match c {
                ';' => Some(ShapeCombine::Semicolon),
                '\'' => Some(ShapeCombine::Apostrophe),
                _ => None,
            }
            && let Some(text) = self.engine.shape_combine(separator)
        {
            return Effect::Changed(Some(self.apply_chinese_western_space_to_text(text)));
        }
        // 形码方案字符集里的非字母字符（声笔的 `'` / `;` / `,` / 数字）也是编码键：
        // 组句前能起一段编码，组句中也继续进编码，不走数字选词 / 标点提交。
        if self.shape_code_char(c)
            && !self.engine.expression_mode()
            && !self.engine.calculator()
            && !self.engine.raw_mode()
        {
            self.engine.push(c);
            return Effect::Changed(None);
        }
        if c.is_ascii_alphabetic() {
            if !event.modifiers.caps {
                // 飞天 42 延迟顶：第 4 码顶前 2 码，留下第 3、4 码
                if let Some(commit) = self.shape_delayed_top(c) {
                    return Effect::Changed(commit);
                }
                // 飞单等方案：达到配置的码长后，下一声母键把首选顶上屏
                if let Some(commit) = self.shape_immediate_top(c) {
                    return Effect::Changed(commit);
                }
                // 形码：四码敲满再按第五个字母 → 先顶掉当前首选，再把这一个字母当新一段编码
                if let Some(commit) = self.shape_fifth_key(c) {
                    return Effect::Changed(commit);
                }
                self.engine.push(c);
                // 形码：四码敲满且只有一个候选 → 自动上屏
                if let Some(text) = self.shape_unique_commit() {
                    return Effect::Changed(Some(text));
                }
                return Effect::Changed(None);
            }
            // Caps 亮着：组句里的拼音先原样上屏，字母按「全角字符」设置交给应用或由我们插全角形
            let raw = self.composing().then(|| self.engine.take_raw());
            let raw = raw.map(|text| self.apply_chinese_western_space_to_text(text));
            let lead = raw.is_none() && self.auto_space_before_char(c);
            self.engine.note_passthrough(c);
            let effect = self.passthrough(c);
            if lead && matches!(effect, Effect::Passthrough) {
                return Effect::Changed(Some(format!(" {c}")));
            }
            return with_prefix(raw, effect, c);
        }
        if !self.composing() {
            // 智能符号：空格按下先吞掉，松开时再按按下时长决定出符号还是空格本身。
            if c == ' ' && self.start_smart_space() {
                return Effect::Changed(None);
            }
            return self.apply_punctuation(c, event);
        }
        self.apply_printable(c, event)
    }

    /// 当前模式开着全角就让 Core 转标点（数字后的 `.` 与小键盘的键保持半角）；转不了的原样交给应用并告知 Core。
    /// 标点的全角 / 半角跟着模式走（英文模式半角、中文模式全角），Caps Lock 不参与；标点没转的再看「全角字符」。
    /// 中文模式先走配置里的符号映射（`[input] punctuation_marks_mapping`），小键盘的键只认里面的 `{kp}` 条目。
    pub(crate) fn apply_punctuation(&mut self, c: char, event: &KeyEvent) -> Effect {
        let english = event.modifiers.english_mode;
        let keypad = codes::is_keypad(event.virtual_key);
        if !english && let Some(mapped) = self.engine.map_symbol(c, keypad) {
            // 两键规则要把上一个键的输出换掉
            self.delete_before = mapped.delete_before;
            return self.complete_pair(c, mapped.text);
        }
        if !keypad
            && self.full_width_punctuation_for(english)
            && let Some(text) = self.engine.punctuate(c)
        {
            return self.complete_pair(c, text);
        }
        let auto_space_lead = self.auto_space_before_char(c);
        self.engine.note_passthrough(c);
        // 没转换的左半边也要补全：半角标点模式下 `(` 不走全角表，`{` 这类干脆不在表里，
        // 它们的成对补全（`()`、`{}`）只能在这条路上做。中英一致：只要开了成对补全、且这个键
        // 没被全角表转换，就补（英文 + 西文符号就是这条路）。
        if !keypad && let Some(close) = pairwise_completion(self.config.pairwise_completion, c) {
            return self.insert_pair(c, c, close);
        }
        let effect = self.passthrough(c);
        if auto_space_lead && matches!(effect, Effect::Passthrough) {
            return Effect::Changed(Some(format!(" {c}")));
        }
        effect
    }

    /// 成对补全（`[input] punctuation_marks_pairwise_completion`）：`text` 是开了补全的左半边时，
    /// 连右半边一起上屏、把光标停在中间（`caret_shift = -1`）；左半边就是右半边的那种（引号）不记跳过。
    fn complete_pair(&mut self, typed: char, text: String) -> Effect {
        let mut chars = text.chars();
        let (Some(open), None) = (chars.next(), chars.next()) else {
            return Effect::Changed(Some(text));
        };
        // 转换后是开符号（`（`、`“`）就按它补；转成了收符号或别的（`’`、`》` 这种——引号交替、
        // 半角标点都会给出）就退回按**敲的那个键**补 ASCII 的一对，否则 `''`、`<>` 在中文模式下
        // 永远补不上（真机上报过）。
        let open = match pairwise_completion(self.config.pairwise_completion, open) {
            Some(_) => open,
            // 转换给的是**收**符号（智能引号交替给出 `“` 和 `”`）：先找回它对应的开符号，
            // 否则会退回下面「按敲的那个键补 ASCII 的一对」，真机表现就是双引号在 “” 和 "" 之间交替
            None => {
                cloudime_platform::pair_open(self.config.pairwise_completion, open).unwrap_or(typed)
            }
        };
        match pairwise_completion(self.config.pairwise_completion, open) {
            Some(close) => self.insert_pair(typed, open, close),
            None => Effect::Changed(Some(text)),
        }
    }

    /// 把 `open` 与配对的 `close` 一起上屏、光标停在中间；记下用户再敲一次右半边时跳过。
    fn insert_pair(&mut self, typed: char, open: char, close: char) -> Effect {
        // 用户下一键会敲的是键盘上那个键（中文全角下敲 `(` 上屏 `（`，配对的还是 `)`）
        let keyboard_close = keyboard_close(close);
        self.pending_close = (keyboard_close != typed).then_some(keyboard_close);
        self.caret_shift = -1;
        Effect::Changed(Some(format!("{open}{close}")))
    }

    /// 英文模式：纯直通，不出候选，字母直接交应用上屏（`eats_key` 那边也放行，应用自己插）。
    /// 缓冲区里还留着上一段拼音时先把它原样上屏，连同这个字母一起由我们插入——Windows 放行是同步的、
    /// 上屏走异步编辑会话，分两步会让应用先插字母再插词。其他键按英文模式那份全角设置转，转不了的交给应用。
    /// 「全角字符」开着时字母也走 [`Self::passthrough`]：DLL 那边会把它们吃掉送来，这里插全角形。
    fn apply_english(&mut self, c: char, event: &KeyEvent) -> Effect {
        let raw = self.composing().then(|| self.engine.take_raw());
        let effect = if c.is_ascii_alphabetic() {
            self.engine.note_passthrough(c);
            self.passthrough(c)
        } else {
            self.apply_punctuation(c, event)
        };
        with_prefix(raw, effect, c)
    }

    /// 本来要直通给应用的一个可见字符：转全角得由我们插（`Changed` 带上转换后的字），不然应用自己插原字符。
    fn passthrough(&self, c: char) -> Effect {
        match self.full_width_char(c) {
            Some(full) => Effect::Changed(Some(full.to_string())),
            None => Effect::Passthrough,
        }
    }

    /// 「全角字符」开着时这个直通字符的全角形；关着或没有全角形为 `None`。
    pub(super) fn full_width_char(&self, c: char) -> Option<char> {
        if self.config.full_width_chars {
            char_width::full_width(c)
        } else {
            None
        }
    }

    /// 组句中的可打印键：数字选当前页第 N 个（没有这一格就进直输段），翻页键翻页，空格选上高亮候选，
    /// 标点先选高亮候选再把整段补完上屏，其余进英文直输段；已在直输段里就一律追加。
    /// 表达式模式（`v1+2`）里数字和运算符进算式。
    fn apply_printable(&mut self, c: char, event: &KeyEvent) -> Effect {
        // 表达式计算面板里：标点一律按西文进算式（忽略全角 / 符号映射那套设置），字母数字也照收。
        // `[` `]` 除外 —— 面板里它们仍然是「移拼音光标」（与 `v` 模式一致）。
        if self.engine.calculator() && c.is_ascii_graphic() && !matches!(c, '[' | ']') {
            self.engine.push(c);
            return Effect::Changed(None);
        }
        let expression = self.engine.expression_mode();
        let name_input = self.engine.name_mode() && c.is_ascii_alphabetic();
        let select_digit = self.engine.v_mode_shortcut_active()
            && (codes::digit(event).is_some()
                || codes::digit_virtual_key(event.virtual_key).is_some());
        if expression && (shortcut::is_expression_char(c) || name_input) && !select_digit {
            self.engine.push(c);
            return Effect::Changed(None);
        }
        // 英文直输段（缓冲区里已有 `-` 这类字符）：可见字符一律追加，数字与翻页键也不再选词 / 翻页；
        // 空格整段原样上屏，空格本身也要在（`hello, world`）。
        // 五笔逐字输入模式里的 `;` / `'` 只是码段分隔，不算英文直输段，空格仍按选候选处理。
        if self.engine.raw_mode()
            && !(self.engine.character_input() && self.engine.shape().is_some())
        {
            if c == ' ' {
                let committed = self.finish_composition();
                self.engine.note_passthrough(c);
                return with_prefix(committed, self.passthrough(c), c);
            }
            if c.is_ascii_graphic() {
                self.engine.push(c);
                return Effect::Changed(None);
            }
        }
        // 主键区这两组键的分工可在设置里交换（`[candidate] candidate_brackets_page`）：
        // 缺省 `[` `]` 移拼音光标、`-` `=` 翻页；交换后反过来。表达式面板固定让方括号移光标。
        // 没在组句时走不到这里（`apply_chinese` 那条路直接按标点处理），所以不组句时 `[` 仍是 `【`。
        let brackets_page = self.config.candidate_brackets_page
            && !self.engine.calculator()
            && !self.engine.expression_mode();
        if matches!(c, '[' | ']') {
            if brackets_page {
                self.page(if c == '[' { -1 } else { 1 });
                return Effect::Navigated;
            }
            if c == '[' {
                self.engine.move_cursor_left();
            } else {
                self.engine.move_cursor_right();
            }
            return Effect::Changed(None);
        }
        // 展开「更多候选项」：候选上没有序号了，数字键改成跳页（1–9 是第 1–9 页，0 是第 10 页）。
        if self.show_more
            && self.candidate_count() > 0
            && let Some(digit) = codes::page_digit(event)
        {
            self.goto_page(if digit == 0 { 9 } else { digit - 1 });
            return Effect::Navigated;
        }
        if let Some(digit) = codes::digit(event)
            && let Some(index) = self.slot_index(digit)
        {
            return Effect::Changed(self.commit_index(index));
        }
        if let Some(step) = codes::page_key(event) {
            if brackets_page {
                if step < 0 {
                    self.engine.move_cursor_left();
                } else {
                    self.engine.move_cursor_right();
                }
                return Effect::Changed(None);
            }
            self.page(step);
            return Effect::Navigated;
        }
        // 形码组合变换：Shift+空格把三码切成三个一简字 / 二简字 + 两个一简字。
        if c == ' '
            && event.modifiers.shift
            && self.engine.shape().is_some()
            && !self.engine.character_input()
            && let Some(text) = self.engine.shape_combine(ShapeCombine::ShiftSpace)
        {
            return Effect::Changed(Some(text));
        }
        // 空格选中高亮候选：和数字一样只是并进组句，剩下拼音继续出候选；整段转换完才整体上屏。
        // 没有任何候选时（`v`、切不动的串）仍把拼音原样上屏，与以前一致。
        if c == ' ' {
            if self.candidate_count() == 0 {
                let raw = self.engine.take_raw();
                return Effect::Changed(
                    (!raw.is_empty()).then(|| self.apply_chinese_western_space_to_text(raw)),
                );
            }
            return Effect::Changed(self.commit_index(self.highlight));
        }
        // 表达式以外的字符不进缓冲区、也不是选词键：先把高亮候选选上、剩余拼音补完整体上屏，
        // 再按没在组句处理这个键（标点按组句外语义转全角）。
        if c != '\'' && expression {
            let committed = self.finish_composition();
            let effect = self.apply_punctuation(c, event);
            return with_prefix(committed, effect, c);
        }
        // 反引号：候选里有英文词时轮换英文候选的大小写（原样 → 全大写 → 首字母大写），不上屏标点。
        // 敲完最后一个字母马上按会落在整句延时里，候选窗里还没有那条含英文词的整句，
        // 这时先把延时按「等够了」补一次查询再看，否则用户会以为反引号失灵。
        if c == '`' && !self.has_english_candidate() && self.engine.sentence_delay_pending() {
            self.engine.flush_sentence_delay();
            self.sentence_since = None;
            self.requery_rescored();
        }
        if c == '`' && self.has_english_candidate() {
            self.engine.cycle_english_case();
            return Effect::Changed(None);
        }
        // 组句里敲标点：先把高亮候选选上、剩余拼音补完整体上屏，再按「没在组句」处理这一键
        // （走符号映射 / 全角标点 / 成对补全）。`-` / `=` 是翻页键（上面已处理），`_` / `+` 与 `'`
        // 由 [`is_commit_punctuation`] 排除，仍进缓冲区。
        // 当前方案把 `;` 当拼音键（微软 / 搜狗的 `ing`）时不吃成标点 —— 落下去进组句
        if is_commit_punctuation(c) && !self.semicolon_is_a_key(c) {
            let committed = self.finish_composition();
            let effect = self.apply_punctuation(c, event);
            return with_prefix(committed, effect, c);
        }
        self.engine.push(c);
        Effect::Changed(None)
    }

    /// 这一键是不是「当前双键拼音方案拿它当拼音键」的 `;`（`Remapping` 里写了 `;` 才算）。
    fn semicolon_is_a_key(&self, c: char) -> bool {
        c == ';'
            && self
                .engine
                .shuangpin()
                .is_some_and(cloudime_core::shuangpin::Table::uses_semicolon)
    }

    /// 数字键在当前页对应的格子下标；这一页没有这一格（`gpt6` 只有三个候选）返回 `None`，数字当内容进缓冲区。
    pub(crate) fn slot_index(&self, digit: usize) -> Option<usize> {
        let page_size = self.page_size();
        let index = self.highlight / page_size * page_size + digit - 1;
        (digit <= page_size && index < self.candidate_count()).then_some(index)
    }

    /// 当前候选里有没有英文词（反引号轮换大小写只在有英文候选时生效）。
    /// 中英混合的整句里也有英文词（`你的电脑CPU型号是什么`），一并算上。
    fn has_english_candidate(&self) -> bool {
        (0..self.candidate_count()).any(|index| {
            self.layout_candidate(index)
                .is_some_and(|candidate| match candidate.kind {
                    CandidateKind::English => true,
                    CandidateKind::Sentence => {
                        candidate.text.chars().any(|c| c.is_ascii_alphabetic())
                    }
                    _ => false,
                })
        })
    }

    /// 飞天的 42 延迟顶：当前正好 3 码、形如 `s x s` 时，再敲一个字母，先把前 2 码的首选
    /// 顶上屏，再把第 3 码和这一键留在新组句里（`zrw` + `o` → 作 + `wo`）。
    fn shape_delayed_top(&mut self, c: char) -> Option<Option<String>> {
        if !c.is_ascii_lowercase() {
            return None;
        }
        let table = self.engine.shape()?;
        if !table.tops_delayed() || self.engine.composition().has_shifted() {
            return None;
        }
        let length = self.engine.shape_code_len()?;
        if length != 3 {
            return None;
        }
        let scope = self.engine.composition().scope().to_owned();
        if !scope.bytes().all(|byte| byte.is_ascii_lowercase()) {
            return None;
        }
        let mut chars = scope.chars();
        let first = chars.next()?;
        let _second = chars.next()?;
        let third = chars.next()?;
        if !is_shape_initials(first) || !is_shape_initials(third) {
            return None;
        }
        let first_two = &scope[..2];
        let rest = &scope[2..];
        self.engine.set_input(first_two);
        let candidate = self
            .engine
            .query()
            .ok()
            .and_then(|query| query.candidates.items.first().cloned());
        let Some(candidate) =
            candidate.filter(|candidate| candidate.kind == CandidateKind::Chinese)
        else {
            self.engine.set_input(&scope);
            return None;
        };
        let Some(commit) = self.engine.commit(&candidate) else {
            self.engine.set_input(&scope);
            return None;
        };
        let commit = self.apply_candidate_spacing(&candidate, commit);
        self.engine.set_input(&format!("{rest}{c}"));
        Some(Some(commit))
    }

    /// 飞单的即时顶功：当前码长达到方案配置的 `[Top] Immediate`，再敲一个**小写声母**时，
    /// 把首选顶上屏，再把这一键当作新一段编码的开头。
    ///
    /// 规则按 sbsrf 的 `table_popping`：
    ///
    /// - 二码：首码是声母、第二码是任意字母时，下一声母顶；
    /// - 三码及以上：首码声母、第二码任意、其余都是笔画元音 `aeuio` 时，下一声母顶。
    ///
    /// 大写键不顶（大写第二 / 第三码是词组入口），已含大写字母的编码也不顶。
    fn shape_immediate_top(&mut self, c: char) -> Option<Option<String>> {
        if !c.is_ascii_lowercase() || !is_shape_initials(c) {
            return None;
        }
        let table = self.engine.shape()?;
        if self.engine.composition().has_shifted() {
            return None;
        }
        let length = self.engine.shape_code_len()?;
        if !table.tops_immediately(length) {
            return None;
        }
        let scope = self.engine.composition().scope();
        if !scope.bytes().all(|byte| byte.is_ascii_lowercase()) {
            return None;
        }
        let mut letters = scope.chars();
        let first = letters.next()?;
        if !is_shape_initials(first) {
            return None;
        }
        if length == 2 {
            // 二码：第二码任意字母
        } else if length >= 3 {
            // 三码起：第二码任意，其余必须是笔画元音
            if !letters.skip(1).all(is_shape_vowel) {
                return None;
            }
        } else {
            return None;
        }
        let candidate = self
            .engine
            .query()
            .ok()
            .and_then(|query| query.candidates.items.first().cloned())?;
        if candidate.kind != CandidateKind::Chinese {
            return None;
        }
        let commit = self.engine.commit(&candidate)?;
        let commit = self.apply_candidate_spacing(&candidate, commit);
        self.engine.push(c);
        Some(Some(commit))
    }

    /// 形码第五码顶字：四码已经敲满时再按一个字母，先把当前首选上屏，再把这一个字母当新一段编码。
    ///
    /// 英文混输开着时**不顶**（第五个字母可能还是英文词的一部分，见 `docs/design/shape-code.md`）。
    /// 返回 `Some(commit)` 表示这一键已经处理（`commit` 是要交给应用的文本，可能为空：
    /// 四码没有任何候选时把这四个键丢掉、第五键起一段新的）。不是纯五笔 / 没敲满就返回 `None`。
    fn shape_fifth_key(&mut self, c: char) -> Option<Option<String>> {
        if !self.config.shape_fifth_key_commit || self.config.shape_mixture_input {
            return None;
        }
        let max = self.engine.shape_max_code_length()?;
        if self.engine.shape_code_len()? != max {
            return None;
        }
        let candidate = self
            .engine
            .query()
            .ok()
            .and_then(|query| query.candidates.items.first().cloned());
        let commit = candidate.and_then(|candidate| {
            let commit = self.engine.commit(&candidate)?;
            Some(self.apply_candidate_spacing(&candidate, commit))
        });
        if commit.is_none() {
            // 四码没有候选（也切不出东西）：这四个键作废，第五键重新起一段
            self.engine.clear();
        }
        self.engine.push(c);
        Some(commit)
    }

    /// 形码四码唯一时自动上屏：敲满最长编码后候选只有一条就上屏。
    fn shape_unique_commit(&mut self) -> Option<String> {
        if !self.config.shape_unique_commit {
            return None;
        }
        let max = self.engine.shape_max_code_length()?;
        if self.engine.shape_code_len()? != max {
            return None;
        }
        let query = self.engine.query().ok()?;
        if query.candidates.items.len() != 1 {
            return None;
        }
        let candidate = &query.candidates.items[0];
        // 英文混输开着时列表末尾可能只有英文词：那不是五笔码，不自动上屏
        if candidate.kind != CandidateKind::Chinese {
            return None;
        }
        let commit = self.engine.commit(candidate)?;
        Some(self.apply_candidate_spacing(candidate, commit))
    }

    /// 把当前组句整段交给应用：先选上高亮候选（可能并进组句），再把剩下的未选拼音原样补完一起上屏。
    /// 返回要交给应用的文本；没有候选时就是缓冲原样上屏。调用后组句已清空。
    fn finish_composition(&mut self) -> Option<String> {
        match self.commit_index(self.highlight) {
            Some(text) => Some(text),
            None => {
                let raw = self.engine.take_raw();
                (!raw.is_empty()).then(|| self.apply_chinese_western_space_to_text(raw))
            }
        }
    }

    pub(crate) fn composing(&self) -> bool {
        !self.engine.composition().is_empty()
    }

    /// 候选窗是不是横排（`[candidate] layout_mode`）：横排收起时方向键的分工与竖排不同
    /// （左右挪高亮、上下翻页，拼音光标改由 `[` `]` 移）。
    fn horizontal(&self) -> bool {
        self.config.layout == LayoutMode::Horizontal
    }
}

/// 杀词后候选窗状态行上的提示。
fn kill_notice(text: &str, user_word: bool, learning: bool) -> String {
    let preview: String = text.chars().take(12).collect();
    let preview = if text.chars().count() > 12 {
        format!("{preview}…")
    } else {
        preview
    };
    if user_word {
        format!("已删掉自造词「{preview}」")
    } else if learning {
        format!("已重置「{preview}」的权重")
    } else {
        format!("「{preview}」没有可清除的学习")
    }
}
