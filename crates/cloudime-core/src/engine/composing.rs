//! 缓冲区与模式：按键进出、光标移动、表达式 / 英文直输等模式判断、标点与上屏链。

use super::commit::LastCommit;
use super::input_log::{INPUT_LOG_VERSION, InputLogEntry, InputLogger, InputSource};
use super::learning::Learner;
use super::{
    AUTO_WORD_THRESHOLD_SAME_BUFFER, ENGLISH_WORD_WEIGHT, Engine, EnglishCase, MappedSymbol,
    RECENT_COMMITS, is_raw, looks_like_english_word, segment_longest_prefix,
};
use crate::composition::Composition;
use crate::shortcut::EXPRESSION_PREFIX;
use std::time::Instant;

/// 直通字符攒到这么多就先写一条，免得长时间纯英文输入时一条攒得没边。
const MAX_PENDING_PASSTHROUGH: usize = 200;

/// 去掉原样上屏里的半角单引号（拼音分隔符）。
fn strip_apostrophes(text: &str) -> String {
    text.chars().filter(|c| *c != '\'').collect()
}

impl Engine {
    /// 中文模式下把半角字符转成全角标点（内置表）；不需要转换返回 `None`。
    pub fn punctuate(&mut self, c: char) -> Option<String> {
        let converted = if self.full_width_punctuation {
            self.punctuation.convert(c)
        } else {
            None
        };
        self.finish_conversion(converted)
    }

    /// 中文模式下配置的符号映射（`[input] punctuation_marks_mapping`，先于全角标点表）；
    /// `keypad` 的键只认 `{kp}` 条目。不需要转换返回 `None`。
    pub fn map_symbol(&mut self, c: char, keypad: bool) -> Option<MappedSymbol> {
        let mapped = self.punctuation.symbol(c, keypad);
        match &mapped {
            Some(mapped) => {
                self.digit_context.clear();
                self.history.record(&mapped.text);
                self.remember_commit(LastCommit::plain(&mapped.text));
                self.passthrough_pending.push_str(&mapped.text);
            }
            None => self.recent_commits.clear(),
        }
        self.chain.reset();
        mapped
    }

    /// 转换出的文本的记账（历史、上屏链、直通段）：没有转换就把上屏链清掉。
    fn finish_conversion(&mut self, converted: Option<String>) -> Option<String> {
        match &converted {
            Some(text) => {
                self.digit_context.clear();
                self.history.record(text);
                self.remember_commit(LastCommit::plain(text));
                // 全角标点与符号也是文本流的一部分，与直通字符攒在一起
                self.passthrough_pending.push_str(text);
            }
            None => self.recent_commits.clear(),
        }
        self.chain.reset();
        converted
    }

    /// 壳把字符原样透传给应用后告知，用于「数字后的点保持半角」，也记入输入历史与输入日志（攒成一条 `passthrough`）。
    pub fn note_passthrough(&mut self, c: char) {
        self.punctuation.note_passthrough(c);
        self.digit_context.note_passthrough(c);
        let text = c.encode_utf8(&mut [0; 4]).to_owned();
        self.history.record(&text);
        self.chain.reset();
        self.remember_commit(LastCommit::plain(&text));
        self.passthrough_pending.push(c);
        if self.passthrough_pending.chars().count() >= MAX_PENDING_PASSTHROUGH {
            self.flush_passthrough();
        }
    }

    /// 壳插入了输入法直接生成的符号文本（智能符号等，不在组句里）：与全角标点走同一条记账。
    pub fn commit_symbol(&mut self, text: &str) {
        self.history.record(text);
        self.remember_commit(LastCommit::plain(text));
        self.passthrough_pending.push_str(text);
        self.punctuation.note_committed(text);
        self.digit_context.clear();
        self.chain.reset();
    }

    /// 把攒着的直通字符写成一条输入日志。上屏、上文断开、会话记录前都调，保证日志里的顺序与真实顺序一致。
    pub(super) fn flush_passthrough(&mut self) {
        if self.passthrough_pending.is_empty() {
            return;
        }
        let text = std::mem::take(&mut self.passthrough_pending);
        self.logger.record(InputLogEntry::Passthrough { text });
    }

    /// 壳告知光标离开了刚才上屏的位置（切换应用、点了别处、停用输入法）：之后上屏的词按句首记。
    /// 上次断开之后有过上屏才往输入日志记一条 `break`，连着失焦几次只记一次。
    pub fn break_chain(&mut self) {
        self.chain.reset();
        self.punctuation.note_caret_moved();
        self.digit_context.clear();
        self.recent_commits.clear();
        self.flush_passthrough();
        if self.committed_since_break {
            self.committed_since_break = false;
            self.logger.record(InputLogEntry::Break {
                app: self.application.clone(),
            });
        }
    }

    /// 壳告知正在输入的应用（exe 文件名），写进输入日志与上下文历史；不知道就给 `None`。
    pub fn set_application(&mut self, app: Option<String>) {
        self.history.set_application(app.as_deref());
        self.digit_context.clear();
        self.application = app;
    }

    /// 焦点进了一个输入框：之前在这个应用里打的字不再当前文。
    pub fn enter_input_box(&mut self) {
        self.history.forget_current();
        self.digit_context.clear();
    }

    /// 壳告知光标离开刚才上屏的位置（移动光标、换输入框、失焦）：数字后标点与数字上下文都作废。
    pub fn note_caret_moved(&mut self) {
        self.punctuation.note_caret_moved();
        self.digit_context.clear();
    }

    /// 组句外退格删掉应用里的一个字符：同步退掉数字计数（只影响标点与数字上下文，不碰学习撤回）。
    pub fn note_passthrough_backspace(&mut self) {
        self.punctuation.note_backspace();
        self.digit_context.note_backspace();
    }

    /// 应用读不到光标前文时，本应用多少秒内上屏的字还当前文（0 表示一直算）。
    pub fn set_context_memory(&mut self, seconds: u64) {
        self.history.set_fresh_for(seconds);
    }

    pub fn application(&self) -> Option<&str> {
        self.application.as_deref()
    }

    /// 壳翻了一页候选：记进这段组句的翻页数（写进输入日志，候选质量的隐式信号）。
    pub fn note_page_turn(&mut self) {
        self.page_turns = self.page_turns.saturating_add(1);
    }

    /// 往输入日志记一条会话信息（版本、平台、本地模型开没开）。壳在启动和打开日志时调。
    pub fn log_session(&mut self, version: &str, platform: &str) {
        self.flush_passthrough();
        self.logger.record(InputLogEntry::Session {
            v: INPUT_LOG_VERSION,
            version: version.to_owned(),
            platform: platform.to_owned(),
            model: self.has_sentence_scorer(),
        });
    }

    /// 组句里要删东西了：第一次删之前把缓冲区留个快照，上屏时对比最终键串，不同就是一次重打（`retype`）。
    fn note_edit(&mut self) {
        if self.retype_snapshot.is_none() && !self.composition.is_empty() {
            self.retype_snapshot = Some(self.composition.text().to_owned());
        }
    }

    /// 壳告知：不在组句时按了退格，删的是应用里刚上屏的文字。从最近一次上屏往前数，一次上屏的字删光了就是「可能选错了」的信号：
    /// 接着重打那段拼音选了别的词，那次记的学习就退回去（见 [`Self::apply_retraction`]）。
    /// 删得比记着的几次上屏加起来还多说明在改别处，全忘掉。
    pub fn note_backspace(&mut self) {
        self.punctuation.note_backspace();
        self.digit_context.note_backspace();
        let Some(commit) = self
            .recent_commits
            .iter_mut()
            .rev()
            .find(|c| !c.is_erased())
        else {
            self.recent_commits.clear();
            self.chain.reset();
            return;
        };
        commit.erased += 1;
        if commit.is_erased() {
            // 刚上屏的词没了，它不再是下一个词的上文
            self.chain.reset();
        }
    }

    /// 记一次上屏到最近上屏列表，超出条数丢最早的。
    pub(super) fn remember_commit(&mut self, commit: LastCommit) {
        if commit.chars == 0 {
            return;
        }
        if self.recent_commits.len() >= RECENT_COMMITS {
            self.recent_commits.remove(0);
        }
        self.recent_commits.push(commit);
    }

    pub fn composition(&self) -> &Composition {
        &self.composition
    }

    /// 从空组句显式进入 v 模式。全拼本来就认 `v` 前缀；双键拼音靠这个强制标志也能进表达式，
    /// 供非全拼的 `Ctrl+Alt+V` 用。
    pub fn start_expression(&mut self) {
        self.clear();
        self.push('v');
        self.forced_expression = true;
    }

    pub fn push(&mut self, c: char) {
        self.last_key = Instant::now();
        // 五笔 V 模式里 `z` 在 v / v# / v@ 后面（body 开头）不当通配也不进组句：吞掉这个键。
        if c == 'z' && self.v_mode_leading_z() {
            return;
        }
        // 直通了 `3` 再接着打拼音，后面的 `.` 不按小数点保持半角
        self.punctuation.note_composing();
        if self.composition.is_empty() {
            // 新一段组句：从这一键起算耗时、翻页与重打；英文候选大小写回到原样
            self.forced_expression = false;
            self.composition_started = Some(Instant::now());
            self.page_turns = 0;
            self.retype_snapshot = None;
            self.english_case = EnglishCase::Lower;
            self.character_selected = false;
        }
        // 全拼里大写字母只当英文：记成拼音串里的英文字面量，不参与拼音匹配；
        // 双键拼音的大写仍是辅助码（按小写进缓冲区，原样上屏时还原）；形码的大写只是 Caps Lock / Shift
        // 卡着敲的编码键，同样按小写进缓冲区、原样还原。
        // 英文模式与英文直输段（`no-Way`）始终原样保留。
        if c.is_ascii_uppercase() && !self.english_mode && !self.raw_mode() {
            if self.shuangpin.is_some() || self.shape.is_some() {
                self.composition.push_shifted(c);
            } else if self.composition.at_upper_tail() {
                // 连续大写（`CPU`）当一段英文文字：上一枚字面量并回缓冲区，这一枚也进去，
                // 才能当英文词参与组句。单个大写字母仍是字面量（`su'A` → 苏A）。
                self.composition.absorb_literal();
                self.composition.push_shifted(c);
            } else {
                self.composition.push_literal(c);
            }
        } else {
            self.composition.push(c);
        }
    }

    /// 退格。有已选文本、且未选拼音的光标停在末尾时，先撤回最后一次选择（把中文还原成它的拼音）；
    /// 否则删掉光标前的一个字符。光标在开头、也没有已选段时返回 `false`。
    pub fn backspace(&mut self) -> bool {
        self.last_key = Instant::now();
        self.note_edit();
        if self.composition.has_selected()
            && self.composition.cursor() == self.composition.buffer_len()
        {
            self.retract_selection();
            return true;
        }
        self.composition.backspace()
    }

    /// 撤回最后一次选择：把它的拼音还原回缓冲区，并把对应的那次上屏记录标成「已被删掉」，
    /// 紧接着选了别的词时由 [`Self::apply_retraction`] 把学习退回去。
    fn retract_selection(&mut self) {
        if let Some(commit) = self
            .recent_commits
            .iter_mut()
            .rev()
            .find(|c| !c.is_erased())
        {
            commit.erased = commit.chars;
        }
        self.composition.unselect_last();
    }

    /// 当前拼音作用域能切出的音节数；用于混合档判断要不要补装含章模型。
    pub fn composition_syllables(&self) -> usize {
        super::segment_longest_prefix(self.composition.scope(), self.use_jian_pin)
            .ok()
            .and_then(|(segmentations, _)| {
                segmentations
                    .first()
                    .map(|segmentation| segmentation.syllables.len())
            })
            .unwrap_or(0)
    }

    pub fn clear(&mut self) {
        self.composition.clear();
        self.chain.leave_buffer();
        // 壳给的光标前文只对这段组句有效，下一段第一键再读
        self.rescoring_before = None;
        self.retype_snapshot = None;
        self.composition_started = None;
        self.page_turns = 0;
        self.forced_expression = false;
        self.z_session.set(false);
        self.shape_keys.borrow_mut().take();
        self.character_selected = false;
        self.traditional_map.borrow_mut().clear();
    }

    pub fn delete_forward(&mut self) -> bool {
        self.note_edit();
        self.composition.delete_forward()
    }

    /// 删掉光标前的一个音节（Core 接口，壳里还没配键）：全拼按最优切分的最后一个音节连同它后面的 `'`，切不动的尾巴整个删；
    /// 英文直输段 / 表达式 / 形码里删最后一段字母或数字，标点一次删一个。
    /// 光标在开头时返回 `false`。
    pub fn delete_syllable_backward(&mut self) -> bool {
        self.note_edit();
        let cursor = self.composition.cursor();
        let before = &self.composition.text()[..cursor];
        let plain = self.raw_mode() || self.expression_mode() || self.shape.is_some();
        let len = unit_len_before(before, plain, self.use_jian_pin);
        self.composition.delete_before_cursor(len)
    }

    /// 光标向左跳过一个音节，遇 `'` 连它一起跳过。光标在开头时返回 `false`。
    pub fn move_cursor_syllable_left(&mut self) -> bool {
        let cursor = self.composition.cursor();
        let before = &self.composition.text()[..cursor];
        let plain = self.raw_mode() || self.expression_mode() || self.shape.is_some();
        let len = unit_len_before(before, plain, self.use_jian_pin);
        len > 0 && (0..len).all(|_| self.composition.move_left())
    }

    /// 光标向右跳过一个音节，遇 `'` 连它一起跳过。光标在末尾时返回 `false`。
    pub fn move_cursor_syllable_right(&mut self) -> bool {
        let cursor = self.composition.cursor();
        let after = &self.composition.text()[cursor..];
        let plain = self.raw_mode() || self.expression_mode() || self.shape.is_some();
        let len = unit_len_after(after, plain, self.use_jian_pin);
        len > 0 && (0..len).all(|_| self.composition.move_right())
    }

    /// 删掉光标前的全部拼音（Core 接口，壳里还没配键），光标后的留着。光标在开头时返回 `false`。
    pub fn delete_to_start(&mut self) -> bool {
        self.note_edit();
        let cursor = self.composition.cursor();
        self.composition.delete_before_cursor(cursor)
    }

    pub fn move_cursor_left(&mut self) -> bool {
        self.composition.move_left()
    }

    pub fn move_cursor_right(&mut self) -> bool {
        self.composition.move_right()
    }

    pub fn move_cursor_home(&mut self) {
        self.composition.move_home();
    }

    pub fn move_cursor_end(&mut self) {
        self.composition.move_end();
    }

    /// 把输入字母串光标移到指定 ASCII 字母之后（不区分大小写；找不到或已在原位返回 `false`）。
    pub fn move_cursor_after_letter(&mut self, letter: char) -> bool {
        self.composition.move_after_letter(letter)
    }

    /// 是否处在表达式模式（缓冲区以固定前缀 `v` 开头）。此时壳应把数字和运算符也交给 [`Self::push`]，而不是当选词键。
    ///
    /// **`v` / `u` / `i` 三种模式仅全键拼音可用**：挂着双键拼音表或形码码表时 `v` 只是一个普通编码键，
    /// 不当表达式（否则 `vhgo` / `v` 会被当成表达式、左下角还会冒出「输入数字或表达式」）。
    pub fn expression_mode(&self) -> bool {
        (self.shuangpin.is_none() && self.shape.is_none() || self.forced_expression)
            && !self.has_custom_phrase()
            && self.composition.text().starts_with(EXPRESSION_PREFIX)
    }

    /// 五笔 V 模式里 `z` 正落在 `v` / `v#` / `v@` 的 body 开头：这个键要吞掉，不进缓冲区。
    /// 取名（`v#`）里每段编码以 `'` 分隔，`'` 后面的第一个 z 也算新一段的开头；
    /// `v@` 的 `'` 后面是车牌字母，不吞（z 可能是合法字母）。
    fn v_mode_leading_z(&self) -> bool {
        let Some(table) = &self.shape else {
            return false;
        };
        if !table.z_modes() || !self.expression_mode() {
            return false;
        }
        let text = self.composition.text();
        matches!(text, "v" | "v#" | "v@") || (text.starts_with("v#") && text.ends_with('\''))
    }

    /// V 模式里当前是日期 / 时间 / 星期 / 现在 / 车牌这类快捷候选（不是数学表达式或数字转换）。
    /// 壳据此把数字键留给「选候选」，而不是塞进算式。
    pub fn v_mode_shortcut_active(&self) -> bool {
        if !self.expression_mode() {
            return false;
        }
        let body = self
            .composition
            .scope()
            .strip_prefix(EXPRESSION_PREFIX)
            .unwrap_or_default();
        if body.starts_with('@') || body.starts_with('#') {
            return !body.is_empty();
        }
        !body.is_empty()
            && ["rq", "sj", "xq", "xz"]
                .iter()
                .any(|code| code.starts_with(body))
    }

    /// 英文直输段：缓冲区里有拼音以外的字符（`no-way`），整段原样上屏、不解析拼音。
    /// 表达式模式优先于它。速成仓颉里的 `;` / `'` 是分隔符，不算直输字符。
    pub fn raw_mode(&self) -> bool {
        let text = self.composition.text();
        if self
            .shape
            .as_ref()
            .is_some_and(crate::shape::Table::cangjie_quick)
        {
            return !text.is_empty()
                && !text.starts_with(EXPRESSION_PREFIX)
                && text
                    .chars()
                    .any(|c| !(c.is_ascii_lowercase() || matches!(c, '\'' | ';')));
        }
        is_raw(text)
    }

    /// 用一段完整拼音替换当前缓冲区，供 CLI 和测试一次性喂入。
    pub fn set_input(&mut self, input: &str) {
        self.composition.clear();
        for c in input.chars() {
            self.push(c);
        }
    }

    /// 逐字输入模式里按回车：把最前面那个**字母**原样并进组句，剩下的字母 / 拼音接着匹配
    /// （`dian'nao'cpu` 选完 电脑 后剩 `cpu`，回车输出 `c`，接着出 `pu` 的候选；再按输出 `p`）。
    /// 一次只吃一个字母：`pu` 按回车是 `p`，不是整个音节。
    /// 返回同上：`None` 还在组句里（或没什么可交的），`Some(text)` 是整段交给应用。
    pub fn commit_literal_letter(&mut self) -> Option<String> {
        if !self.character_input {
            return None;
        }
        let scope = self.composition.scope().to_owned();
        let (start, first) = scope.char_indices().find(|(_, c)| *c != '\'')?;
        let end = start + first.len_utf8();
        // 按 Shift 敲的这个字母按原样还原（缓冲区里是小写，`shifted` 记着大小写）
        let letters = if self.composition.is_shifted_span(start, end) {
            first.to_ascii_uppercase().to_string()
        } else {
            first.to_string()
        };
        self.composition.select_prefix(&letters, end);
        // 还有没选的拼音：先留在组句里，等后面选完或回车再整段上屏。
        if !self.composition.text().is_empty() {
            return None;
        }
        // 整段都选完了（最后一段是原样字母）：已选文本一次性交给应用，与普通上屏同样的记账。
        let text = self.composition.selected_text();
        self.log_commit(&letters, &text, InputSource::Raw);
        self.meter_commit(&text, InputSource::Raw, false);
        self.punctuation.note_committed(&text);
        self.digit_context.note_committed(&text);
        self.history.record(&text);
        self.remember_commit(LastCommit::plain(&letters));
        self.clear();
        Some(text)
    }

    /// Insert：只上屏组句里**已经选定**的部分，未选的拼音直接丢掉；一段都没选返回 `None`
    ///（那就只是把拼音丢掉，不往文档里写东西）。已选段在选中时已各自记过上屏记录，这里不再补记。
    pub fn take_selected(&mut self) -> Option<String> {
        let text = self.composition.selected_text();
        self.clear();
        (!text.is_empty()).then_some(text)
    }

    /// 原样上屏时那串文本。双键拼音下看配置的 `[input] show_raw_input`：
    /// 开（缺省）= 敲的原始按键（`ypdo`）；关 = 展开后的完整拼音（`ypdo` → `yunduo`，`'` 不上屏）。
    fn raw_commit_text(&self) -> String {
        let typed = self.composition.typed_text();
        let typed = if self
            .shape
            .as_ref()
            .is_some_and(crate::shape::Table::cangjie_quick)
        {
            typed
                .chars()
                .filter(|c| !matches!(c, '\'' | ';'))
                .collect::<String>()
        } else {
            strip_apostrophes(&typed)
        };
        let Some(table) = &self.shuangpin else {
            return typed;
        };
        // 开了辅助码、第一个键敲了大写：把它压成小写（与候选窗里显示的那份一致）
        let typed = table.lowered_leading_key(&typed).into_owned();
        if self.show_raw_input {
            return typed;
        }
        match table.expand(&typed).first() {
            Some(expansion) => expansion.to_pinyin().replace('\'', ""),
            None => typed,
        }
    }

    /// 放弃当前组句，原样返回给壳（通常是用户按回车要上屏字母本身）：
    /// 已选文本 + 剩余拼音原样（Shift 还原、去掉手敲的分隔符 `'`）。
    /// 双键拼音下上屏什么看方案的 `RawInput`（见 [`Self::raw_commit_text`]）。
    pub fn take_raw(&mut self) -> String {
        let selected = self.composition.selected_text();
        let keys = self.raw_commit_text();
        let mut raw = selected;
        raw.push_str(&keys);
        if raw.is_empty() {
            // 壳在回车 / 失焦时不管有没有在组句都会来一趟：空的不记日志、不计统计
            self.clear();
            self.chain.reset();
            return raw;
        }
        // 已选段在选中时已各自记过一条上屏记录，这里只补未选拼音那一段，删应用文字时逐条对得上。
        self.log_commit(&keys, &keys, InputSource::Raw);
        // 原样上屏的是个英文词（`gist`）：记进个人英文词表，下次直接出候选。
        // 形码的编码不是英文词，按回车原样上屏也不要收进英文词表。
        let english_word =
            self.shape.is_none() && looks_like_english_word(&keys, self.english_mode);
        if english_word {
            self.learner.learn_english(&keys);
        }
        self.meter_commit(&raw, InputSource::Raw, english_word);
        self.composition.clear();
        self.forced_expression = false;
        self.traditional_map.borrow_mut().clear();
        self.remember_commit(LastCommit::plain(&keys));
        self.punctuation.note_committed(&raw);
        self.digit_context.note_committed(&raw);
        self.history.record(&raw);
        self.chain.reset();
        raw
    }

    /// Ctrl + 回车：与 [`Self::take_raw`] 一样原样上屏，但先把这一串记一次；同一串（大小写不敏感）记够
    /// [`AUTO_WORD_THRESHOLD_SAME_BUFFER`] 次就作为英文自造词收进用户词库，权重 [`ENGLISH_WORD_WEIGHT`]。
    pub fn take_raw_english(&mut self) -> String {
        let keys = strip_apostrophes(&self.composition.typed_text());
        if !keys.is_empty() {
            // 记录键用小写：同一串大小写不同也算同一串
            let key = keys.to_ascii_lowercase();
            self.learner.record_choice(&key, &key);
            if self.learner.choice_weight(&key, &key) >= AUTO_WORD_THRESHOLD_SAME_BUFFER {
                tracing::debug!(raw = %keys, "原样字母记够两次，收进用户词库（英文）");
                self.learner.learn_english_word(&keys, ENGLISH_WORD_WEIGHT);
            }
        }
        self.take_raw()
    }
}

/// 光标后的第一个「单位」占几个字节：先跳过紧跟的 `'`，再算一个音节；规则同 [`unit_len_before`]。
fn unit_len_after(after: &str, plain: bool, abbreviations: bool) -> usize {
    let trimmed = after.trim_start_matches('\'');
    let separators = after.len() - trimmed.len();
    let Some(first) = trimmed.chars().next() else {
        return separators;
    };
    if plain || !first.is_ascii_lowercase() {
        let run = if first.is_ascii_alphanumeric() {
            trimmed
                .chars()
                .take_while(char::is_ascii_alphanumeric)
                .map(char::len_utf8)
                .sum()
        } else {
            first.len_utf8()
        };
        return separators + run;
    }
    let syllable = match segment_longest_prefix(trimmed, abbreviations) {
        Ok((segmentations, _)) => segmentations
            .first()
            .and_then(|s| s.syllables.first())
            .map_or(1, |s| s.text.len()),
        Err(_) => 1,
    };
    separators + syllable
}

/// 光标前的最后一个「单位」占几个字节：拼音里是一个音节（连同它后面的 `'`），见 [`Engine::delete_syllable_backward`]。
fn unit_len_before(before: &str, plain: bool, abbreviations: bool) -> usize {
    let trimmed = before.trim_end_matches('\'');
    let separators = before.len() - trimmed.len();
    let Some(last) = trimmed.chars().last() else {
        return separators;
    };
    // 直输段 / 表达式，或末尾不是字母：字母数字连成一段删，其他字符一次一个
    if plain || !last.is_ascii_lowercase() {
        let run = if last.is_ascii_alphanumeric() {
            trimmed
                .chars()
                .rev()
                .take_while(char::is_ascii_alphanumeric)
                .map(char::len_utf8)
                .sum()
        } else {
            last.len_utf8()
        };
        return separators + run;
    }
    let syllable = match segment_longest_prefix(trimmed, abbreviations) {
        Ok((_, tail)) if !tail.is_empty() => tail.len(),
        Ok((segmentations, _)) => segmentations
            .first()
            .and_then(|s| s.syllables.last())
            .map_or(1, |s| s.text.len()),
        Err(_) => 1,
    };
    separators + syllable
}
