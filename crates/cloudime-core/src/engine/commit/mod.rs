//! 上屏：按候选消耗缓冲区、对齐音节、学习与撤销、自动造词。

use super::alignment::Alignment;
use super::input_log::{InputLogEntry, InputLogger, InputSource};
use super::learning::Learner;
use super::query::EnglishTail;
use super::{
    AUTO_WORD_MAX_CHARS, AUTO_WORD_THRESHOLD, AUTO_WORD_THRESHOLD_SAME_BUFFER,
    EXPLICIT_TRANSITION_WEIGHT, Engine, choice_key, segment_longest_prefix,
};
use crate::candidate::{Candidate, CandidateKind};
use crate::correction::typo;
use crate::{parser, sentence};
use cloudime_dictionary::Dictionary;

mod chain;
mod last;
mod transition;

pub(super) use chain::CommitChain;
pub use last::LastCommit;
pub(super) use last::SkippedPenalty;
pub use transition::Transition;

/// 形码多字词第一次记成用户词时的初始权重；之后同一词再选只更新已有值。
const SHAPE_USER_WORD_WEIGHT: f64 = 1000.0;

impl Engine {
    /// 选中一个候选：记入学习，从缓冲区消耗掉它对应的拼音，并把这一选择并进组句。
    ///
    /// 返回 `None` 表示还留在组句里（这次选的文本并进已选段，后面还有未选拼音，壳应接着 [`Self::query`]）；
    /// 返回 `Some(text)` 表示整段转换完了，`text` 是「已选文本 + 本次」拼起来的整体上屏文本，组句已清空。
    ///
    /// 候选比输入短时（`kaifazhe` 选了 开发），剩余拼音留在缓冲区；候选的最后一个音节比输入长时
    /// （`kaif` 选了 开发），把输入吃完。选中不立刻落进文档，等整段转换完或回车 / 标点时再一次性交给应用。
    pub fn commit(&mut self, candidate: &Candidate) -> Option<String> {
        self.commit_with(candidate, InputSource::from(candidate.kind), None, true)
    }

    /// 上屏一个**不参与撤回学习**的候选（`u@` 拆字 / `u#` 码点）：照常消耗整段作用域、记历史与
    /// 输入日志，但不检查 / 撤回上一次删掉的同键学习（`Shortcut` 本身也不记词频与选择学习）。
    pub fn commit_without_retraction(&mut self, candidate: &Candidate) -> Option<String> {
        self.commit_with(candidate, InputSource::from(candidate.kind), None, false)
    }

    /// 上屏这个候选的**译文**（本地词典的翻译 Tip）：拼音消耗、学习、个人 n-gram、自动造词都按**候选**
    /// 来（用户选的是它），只有落进文档 / 日志 / 历史的文本换成 `translation`。
    ///
    /// 返回同上：`None` 还在组句里，`Some(text)` 是整段交给应用。
    pub fn commit_translation(
        &mut self,
        candidate: &Candidate,
        translation: &str,
    ) -> Option<String> {
        self.commit_with(candidate, InputSource::Translation, Some(translation), true)
    }

    /// 上屏候选里截出的文本（快速以词定字）：拼音消耗、学习、个人 n-gram 与自动造词按**候选**本身，
    /// 落进文档的文本换成 `text`。
    pub fn commit_excerpt(&mut self, candidate: &Candidate, text: &str) -> Option<String> {
        self.commit_with(
            candidate,
            InputSource::from(candidate.kind),
            Some(text),
            true,
        )
    }

    /// [`Self::commit`] 的内部形式：`source` 写进输入日志（来源不同时的记录字段），
    /// `output` 是「落进文档的文本」与候选不同的那一档（翻译 Tip / 截取首尾字），普通上屏传 `None`。
    pub(super) fn commit_with(
        &mut self,
        candidate: &Candidate,
        source: InputSource,
        output: Option<&str>,
        retract: bool,
    ) -> Option<String> {
        // 逐字输入模式里选过字：这段组句上屏前尝试造词（设置项在 Engine 上）。
        if self.character_input && candidate.kind == CandidateKind::Chinese {
            self.character_selected = true;
        }
        let traditional_text = candidate.text.clone();
        let mut candidate_owned = candidate.clone();
        if self.traditional
            && let Some(simp) = self.traditional_map.borrow().get(&candidate_owned.text)
        {
            candidate_owned.text = simp.clone();
        }
        let candidate = &candidate_owned;
        // 轻量隐式负反馈：同一串拼音下首位展示的是用户词，但用户跳过它改选了别的完整候选。
        let skipped_penalty = {
            let scope = self.composition.scope().to_owned();
            let lead = self
                .last_query
                .borrow()
                .as_ref()
                .filter(|snapshot| snapshot.scope == scope)
                .and_then(|snapshot| snapshot.candidates.first().cloned())
                .filter(|lead| lead != &candidate.text);
            if let Some(lead) = lead
                && matches!(
                    candidate.kind,
                    CandidateKind::Chinese | CandidateKind::Sentence
                )
                && scope.chars().filter(|c| *c != '\'').count() >= 2
                && self.learner.has_user_word(&lead)
            {
                let input = choice_key(&scope, scope.len());
                let delta = self.learner.penalize_skipped(&input, &lead);
                (!delta.is_empty()).then_some(SkippedPenalty {
                    input,
                    text: lead,
                    delta,
                })
            } else {
                None
            }
        };
        // V 模式取名：这一下若是完整人名（不是中途选的姓 / 名字字），整段上屏后收进用户自造词库。
        let name_word = (self.v_mode_name_word
            && candidate.kind == CandidateKind::Shortcut
            && self.name_mode()
            && !self.name_selection_keeps_composing(&candidate.text)
            && !self.private)
            .then(|| candidate.text.clone());
        // 落进文档的文本：普通上屏就是候选（含简体 / 繁体映射），翻译 / 截取时是传入的那段文本
        let text = output.unwrap_or(&traditional_text);
        // 整句不是一个词，不记词频；按路径上的词逐条记转移（喂个人 n-gram），路径要在拼音消耗前重算
        let sentence_words = (candidate.kind == CandidateKind::Sentence)
            .then(|| self.sentence_words(candidate))
            .flatten();
        // 下面每条路都可能改学习数据，格子候选的排序跟着变
        self.forget_span_cache();
        // 一段拼音里的第一个词：记下整段的学习键，整段分几次选完时合起来看（见 [`Self::finish_buffer`]）；
        // `split` 表示这次上屏接在同一段拼音里前一次上屏之后
        let split = self.chain.same_buffer();
        if !split {
            let (_, key) = self.whole_scope();
            self.chain.begin_buffer(key);
        }
        let mut typos = Vec::new();
        let shape_keys = self.shape_keys.borrow_mut().take();
        // 音节纠错候选：临时权重已经按 90% 算过，上屏不学词频 / 选择次数，免得更正过的错误拼音
        // 反过来抬高正确词。
        let proofread = candidate.syllable_correction.is_some();
        let mixed_literal_input = matches!(
            candidate.kind,
            CandidateKind::Chinese | CandidateKind::Sentence | CandidateKind::English
        )
        .then(|| self.literal_candidate_input(candidate))
        .flatten();
        let mut full_choice = None;
        let (consumed, input) = match candidate.kind {
            CandidateKind::Chinese => {
                if !proofread {
                    self.learner.record(candidate);
                }
                // 形码多字词记成用户词：下次同一编码的前缀下它排在最前；单字不记。
                // 只认上一次查询确实是形码的候选（拼音反查 / 笔画反查的候选不记）。
                if !proofread
                    && candidate.text.chars().count() >= 2
                    && let Some(keys) = shape_keys.as_deref()
                    && let Some(table) = self.shape.as_ref()
                {
                    if table.cangjie() {
                        for code in table.encode_cangjie_phrase(&candidate.text) {
                            self.learner.learn_shape_word(
                                &code,
                                &candidate.text,
                                SHAPE_USER_WORD_WEIGHT,
                            );
                        }
                    } else if let Some(code) = candidate.syllables.first()
                        && code.starts_with(keys)
                    {
                        self.learner.learn_shape_word(
                            code,
                            &candidate.text,
                            SHAPE_USER_WORD_WEIGHT,
                        );
                    }
                }
                // Z 模式（临时拼音）上屏的词语：按当前形码方案的造词规则收进用户词库，码表里已有就不造。
                if !proofread && self.z_session.get() && self.shape_z_auto_learn {
                    self.learn_z_mode_word(&candidate.text);
                }
                let (consumed, input) = match &mixed_literal_input {
                    Some(typed) => (
                        self.composition.scope().len(),
                        choice_key(typed, typed.len()),
                    ),
                    None => self.consumed_by(candidate),
                };
                if !proofread {
                    full_choice = self.record_choice_with_reading(
                        &input,
                        &candidate.text,
                        &candidate.syllables,
                    );
                    if mixed_literal_input.is_none() {
                        typos = self.accepted_typos(candidate);
                    }
                }
                (consumed, input)
            }
            CandidateKind::Sentence => {
                typos = self.accepted_typos(candidate);
                match &mixed_literal_input {
                    Some(typed) => (
                        self.composition.scope().len(),
                        choice_key(typed, typed.len()),
                    ),
                    None => self.consumed_by(candidate),
                }
            }
            // 英文词与快捷候选对应整段作用域；选中的英文词记次数并进个人英文词表，下次同样的前缀它靠前
            CandidateKind::English | CandidateKind::Shortcut | CandidateKind::Custom => {
                if candidate.kind == CandidateKind::English {
                    self.learner.record(candidate);
                    self.learner.learn_english(&candidate.text);
                }
                match &mixed_literal_input {
                    Some(typed) => (
                        self.composition.scope().len(),
                        choice_key(typed, typed.len()),
                    ),
                    None => self.whole_scope(),
                }
            }
        };
        if retract {
            self.apply_retraction(&input, &candidate.text, &candidate.syllables);
        }
        self.recording.clear();
        for (typed, intended) in &typos {
            tracing::debug!(typed, intended, "记录敲错");
            self.learner.record_typo(typed, intended);
        }
        let keys =
            self.composition.scope()[..consumed.min(self.composition.scope().len())].to_owned();
        let log_id = self.log_commit(&keys, text, source);
        self.meter_commit(text, source, false);
        // 上屏的中文词记进词汇记录（英文候选、整句等不算「一个词」）
        if self.recording_vocabulary() && matches!(candidate.kind, CandidateKind::Chinese) {
            self.vocabulary.record_commit(&candidate.text);
        }
        // 选中：拼音移出缓冲区、并进已选段；`buffer_left` 看的是还没转换的未选拼音。
        if mixed_literal_input.is_some() {
            self.composition
                .select_prefix_dropping_literals(text, consumed);
        } else {
            self.composition.select_prefix(text, consumed);
        }
        if self.composition.text().is_empty() {
            // 组句结束：z 模式会话也结束（下一次按键重新判断）
            self.z_session.set(false);
        }
        let buffer_left = !self.composition.text().is_empty();
        let mut handled_word = None;
        match candidate.kind {
            CandidateKind::Chinese => {
                // 形码的「音节」是编码，不能拿它造用户词（自造词的读音会变成码）；
                // 词转移照常记，拼音与形码共用同一套词汇上下文。
                handled_word = self.record_word(
                    &candidate.text,
                    &candidate.syllables,
                    EXPLICIT_TRANSITION_WEIGHT,
                    // 音节纠错候选不自动造词：否则反复选会把正确词写进用户词库、变相抬高权重。
                    self.shape.is_none() && !proofread,
                    buffer_left,
                );
            }
            CandidateKind::Sentence => match sentence_words {
                Some(words) => {
                    // 句末的英文词（我想学好rust 的 rust）记进个人英文词表，和英文候选上屏一样
                    if let Some(word) = words.last().filter(|w| is_english_word(w)) {
                        self.learner.learn_english(&word.text);
                    }
                    // 紧接着同一段拼音里自选的词（`jidiaole` 选了 挤，剩下的 掉了 走整句）：接缝是用户自己定的，
                    // 第一个词的转移按自选记双份。不参与两词造词：我 + 的… 这种接缝太常见、转移计数早就够了，
                    // 会把 我的 一类造成用户词；整段合成词由 [`Self::finish_buffer`] 管
                    let junction = self.chain.same_buffer() && self.chain.previous().is_some();
                    let last = words.len() - 1;
                    for (index, word) in words.iter().enumerate() {
                        let times = if index == 0 && junction {
                            EXPLICIT_TRANSITION_WEIGHT
                        } else {
                            1
                        };
                        let _ = self.record_word(
                            &word.text,
                            &word.syllables,
                            times,
                            false,
                            buffer_left || index < last,
                        );
                    }
                }
                None => self.chain.reset(),
            },
            CandidateKind::English | CandidateKind::Shortcut | CandidateKind::Custom => {
                self.chain.reset()
            }
        }
        // 一次整句上屏里的几个词不算分段选，只有这段拼音经过至少两次上屏才合起来看
        let (phrase, phrase_full) = if split && !buffer_left {
            match self.finish_buffer(handled_word.as_deref()) {
                Some((key, text, full)) => (Some((key, text)), full),
                None => (None, None),
            }
        } else {
            (None, None)
        };
        self.punctuation.note_committed(text);
        self.digit_context.note_committed(text);
        self.history.record(text);
        let learned = matches!(
            candidate.kind,
            CandidateKind::Chinese | CandidateKind::Sentence
        );
        let commit = if learned {
            LastCommit {
                text: text.to_owned(),
                chars: text.chars().count(),
                input,
                syllables: candidate.syllables.clone(),
                chosen: (candidate.kind == CandidateKind::Chinese && !proofread)
                    .then(|| candidate.text.clone()),
                full_choice,
                transitions: std::mem::take(&mut self.recording),
                typos,
                erased: 0,
                log_id,
                phrase,
                phrase_full,
                skipped_penalty,
            }
        } else {
            let mut plain = LastCommit::plain(text);
            plain.chars = text.chars().count();
            plain
        };
        self.remember_commit(commit);
        if buffer_left {
            // 还有未选拼音：这次选择只是并进组句，等后面选完或回车 / 标点再整体交给应用。
            None
        } else {
            // 整段转换完：已选文本（这次选择的文本已并进去）+ 本次一起交给应用，组句清空。
            if self.character_input_word && self.character_selected && !self.private {
                self.create_character_word();
            }
            if let Some(name) = name_word {
                self.create_name_word(&name);
            }
            let selected = self.composition.selected_text();
            self.composition.clear();
            self.forced_expression = false;
            Some(selected)
        }
    }

    /// 一段拼音分几次选完了（`jidiaole` 先选 挤、剩下的走整句 掉了）：这几个词合起来就是用户对这段拼音的答案。
    /// 记一次「整段拼音 → 合成词」的选择；选到 [`AUTO_WORD_THRESHOLD_SAME_BUFFER`] 次、词库里没有、
    /// 不超过 [`AUTO_WORD_MAX_CHARS`] 字就造成用户词，下次整段打出来它直接排第一。返回记下的选择，撤销时退回。
    /// `handled` 是这次上屏时 `try_auto_word` 已经处理过的合成词（学习或复用），别再重复记一次。
    pub(super) fn finish_buffer(
        &mut self,
        handled: Option<&str>,
    ) -> Option<(String, String, Option<String>)> {
        let words = self.chain.buffer_words();
        if words.len() < 2 {
            return None;
        }
        let text: String = words.iter().map(|(t, _)| t.as_str()).collect();
        let syllables: Vec<String> = words.iter().flat_map(|(_, s)| s.iter().cloned()).collect();
        let chars = text.chars().count();
        let key = self.chain.buffer_key().to_owned();
        if key.is_empty() || chars > AUTO_WORD_MAX_CHARS || chars != syllables.len() {
            return None;
        }
        let full = self.record_choice_with_reading(&key, &text, &syllables);
        let candidate = Candidate {
            text,
            display: None,
            kind: CandidateKind::Chinese,
            syllables,
            reading: None,
            auxiliary: None,
            auxiliary_typed: None,
            syllable_correction: None,
        };
        if handled != Some(candidate.text.as_str()) {
            if self.knows_word(&candidate) {
                // 已经收进用户词库的合成词，再分次选一遍也算复用一次，权重跟着涨、自动词转正。
                self.learner.reuse_user_word(&candidate.text);
            } else if self.choice_weight_with_reading(&key, &candidate.text, full.as_deref())
                >= AUTO_WORD_THRESHOLD_SAME_BUFFER
            {
                tracing::debug!(text = %candidate.text, "整段拼音分次选完，自动造词");
                let weight = self.initial_user_weight(&candidate.text, &candidate.syllables);
                self.learner
                    .learn_word(&candidate.text, &candidate.syllables, weight);
            }
        }
        Some((key, candidate.text, full))
    }

    /// Ctrl + 数字 上屏整句候选时调：把「整段输入 → 这个整句」记一次选择，并（≤[`AUTO_WORD_MAX_CHARS`] 字、
    /// 词库里没有、记够 [`AUTO_WORD_THRESHOLD_SAME_BUFFER`] 次时）收进用户自造词库。
    /// 要在 [`Self::commit`] **之前**调：整段输入键还没被消耗，记选择用的键才对得上。返回这次是否刚好收进词库。
    pub fn remember_sentence(&mut self, candidate: &Candidate) -> bool {
        if candidate.kind != CandidateKind::Sentence {
            return false;
        }
        let chars = candidate.text.chars().count();
        if chars == 0 || chars > AUTO_WORD_MAX_CHARS || chars != candidate.syllables.len() {
            return false;
        }
        let (_, key) = self.whole_scope();
        if key.is_empty() {
            return false;
        }
        let full = self.record_choice_with_reading(&key, &candidate.text, &candidate.syllables);
        if self.knows_word(candidate) {
            self.learner.reuse_user_word(&candidate.text);
            return false;
        }
        if self.choice_weight_with_reading(&key, &candidate.text, full.as_deref())
            < AUTO_WORD_THRESHOLD_SAME_BUFFER
        {
            return false;
        }
        tracing::debug!(text = %candidate.text, "整句候选记够两次，收进用户词库");
        let weight = self.initial_user_weight(&candidate.text, &candidate.syllables);
        self.learner
            .learn_word(&candidate.text, &candidate.syllables, weight);
        true
    }

    /// 最近删掉的上屏里有一次是同一段拼音（或它的前缀）、这次却选了别的词：把那次记的学习退回去。
    /// 删掉几个词再从头重打是常事（「沃德 书」删掉重打成「我的 书」），所以往前找最近一次删干净的同段拼音；
    /// 重打后选的还是同一个词就不算选错，只把那条记录丢掉。这次的拼音与删掉的哪次都对不上时，删掉的那些当作在改别处，全忘掉。
    pub(super) fn apply_retraction(&mut self, input: &str, text: &str, syllables: &[String]) {
        // 上屏的词只删了尾部，接着补上另一个词（你比我 → 帮我）：按「替换词」纠正。
        // 只有被删掉的那段键本来也能打出新选的词时才算选错；补选回被删的同一个词不算替换。
        let partial = self
            .recent_commits
            .last()
            .filter(|commit| {
                commit.erased > 0 && commit.erased < commit.chars && !commit.syllables.is_empty()
            })
            .cloned();
        if let Some(last) = partial {
            let erased = last.erased.min(last.syllables.len());
            let kept = last.syllables.len() - erased;
            let suffix_key_len = if kept == 0 {
                0
            } else {
                self.align(&last.input, &last.syllables[..kept]).consumed
            };
            let suffix_key = &last.input[suffix_key_len.min(last.input.len())..];
            let suffix_chars = erased.min(last.text.chars().count());
            let suffix: String = last
                .text
                .chars()
                .rev()
                .take(suffix_chars)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            if suffix != text && self.keys_spell(suffix_key, syllables) {
                self.recent_commits.pop();
                let prefix: String = last
                    .text
                    .chars()
                    .take(last.text.chars().count().saturating_sub(suffix_chars))
                    .collect();
                tracing::debug!(wrong = %suffix, chosen = %text, "只删词尾后改选，按替换纠正");
                self.logger.record(InputLogEntry::Retract {
                    of: last.log_id,
                    text: suffix,
                    chosen: text.to_owned(),
                });
                self.unrecord_commit(&last);
                let previous = sentence::segment_text(&prefix, &*self.language_model)
                    .and_then(|clauses| clauses.last().and_then(|words| words.last()).cloned())
                    .or_else(|| prefix.chars().last().map(|c| c.to_string()));
                if let Some(previous) = previous {
                    self.learner.record_transition(
                        sentence::Context {
                            previous: Some(&previous),
                            earlier: None,
                        },
                        text,
                        EXPLICIT_TRANSITION_WEIGHT,
                    );
                }
                return;
            }
        }
        let Some(index) = self
            .recent_commits
            .iter()
            .rposition(|c| c.is_erased() && c.same_input(input))
        else {
            // 删掉的那次拼音与这次相近但不同（wode 删了重打 wodi）：重打了键，记进输入日志给敲错纠正当样本；学习不动
            if let Some(erased) = self
                .recent_commits
                .iter()
                .rev()
                .find(|c| c.is_erased() && is_retyped(&c.input, input))
            {
                self.logger.record(InputLogEntry::Retype {
                    before: erased.input.clone(),
                    after: input.to_owned(),
                    of: erased.log_id,
                });
            }
            self.recent_commits.retain(|c| !c.is_erased());
            return;
        };
        let last = self.recent_commits.remove(index);
        if last.text == text {
            return;
        }
        tracing::debug!(retracted = %last.text, chosen = %text, "上次选错了，撤销它的学习");
        self.logger.record(InputLogEntry::Retract {
            of: last.log_id,
            text: last.text.clone(),
            chosen: text.to_owned(),
        });
        self.unrecord_commit(&last);
    }

    /// 把一次上屏记下的学习退回去；普通撤回与「只删词尾后替换」共用。
    fn unrecord_commit(&mut self, last: &LastCommit) {
        if let Some(chosen) = &last.chosen {
            self.learner.unrecord(chosen);
            self.learner.unrecord_choice(&last.input, chosen);
            if let Some(full) = &last.full_choice {
                self.learner.unrecord_choice(full, chosen);
            }
        }
        for transition in &last.transitions {
            self.learner.unrecord_transition(
                transition.context(),
                &transition.word,
                transition.times,
            );
        }
        for (typed, intended) in &last.typos {
            self.learner.unrecord_typo(typed, intended);
        }
        if let Some((key, phrase)) = &last.phrase {
            self.learner.unrecord_choice(key, phrase);
            if let Some(full) = &last.phrase_full {
                self.learner.unrecord_choice(full, phrase);
            }
        }
        if let Some(penalty) = &last.skipped_penalty {
            self.learner
                .restore_skipped(&penalty.input, &penalty.text, penalty.delta);
        }
    }

    /// 这串键是否正好能打出这些音节的词：每个音节都对上、键也用完。
    pub(in crate::engine) fn keys_spell(&self, input: &str, syllables: &[String]) -> bool {
        if input.is_empty() || syllables.is_empty() {
            return false;
        }
        let mut typos = Vec::new();
        self.align_full(input, 0, syllables, &mut typos)
            .is_some_and(|alignment| alignment.consumed == input.len())
    }

    /// 这个候选上屏算接受了哪些音节级敲错：纠错读法按那处编辑换算，普通读法靠对齐时对上的敲错变体。
    pub(super) fn accepted_typos(&self, candidate: &Candidate) -> Vec<(String, String)> {
        // 双键拼音下敲的不是拼音本身（`vhgo` 对 `zhong'guo`），「敲错」这套对不上，不记；
        // 形码（含 z 模式）的编码 / 带前导 z 的拼音串也不是敲错样本，同样不记。
        if self.shuangpin.is_some() || self.shape.is_some() {
            return Vec::new();
        }
        let keys = self.composition.scope();
        if let Some(correction) = self.correction_reading_for(keys, &candidate.syllables) {
            let alignment = self.align(&correction.corrected, &candidate.syllables);
            let mut typos = alignment.typos;
            typos.extend(correction.typo_pair(alignment.consumed));
            return typos;
        }
        self.align(keys, &candidate.syllables).typos
    }

    /// 整句候选对应的词序列：重算一次整句转换，文本对得上才算（对不上说明候选来自别处，不记）。
    /// 末尾是英文词的整句（我想学好rust 的 rust）先按头段试，英文词作为最后一个词（音节就是敲的字母）。
    pub(super) fn sentence_words(
        &self,
        candidate: &Candidate,
    ) -> Option<Vec<sentence::SentenceWord>> {
        let scope = self.composition.scope();
        if let Some(tail) = self.split_english_tail(scope)
            && let Some(words) = self.mixed_words(scope, &tail, &candidate.text)
        {
            return Some(words);
        }
        let conversion = {
            let (segmentations, _) = segment_longest_prefix(scope, self.use_jian_pin).ok()?;
            self.convert_sentence_cached(&segmentations.first()?.patterns())?
        };
        (conversion.text == candidate.text).then_some(conversion.words)
    }

    /// 头段拼音的转换加上英文尾段，与 `text` 对得上时的词序列。
    fn mixed_words(
        &self,
        scope: &str,
        tail: &EnglishTail,
        text: &str,
    ) -> Option<Vec<sentence::SentenceWord>> {
        let segmentations =
            parser::segment_with(&scope[..tail.head_len], self.use_jian_pin).ok()?;
        let mut conversion = self.convert_sentence_cached(&segmentations.first()?.patterns())?;
        conversion.text.push_str(&tail.word);
        if conversion.text != text {
            return None;
        }
        conversion.words.push(sentence::SentenceWord {
            text: tail.word.clone(),
            syllables: vec![scope[tail.head_len..].to_owned()],
            placeholder: false,
        });
        Some(conversion.words)
    }

    /// 全拼里带大写英文字面量的候选（`Cweichudao` → `C位出道`、`Run` → `Run`）：
    /// 字面量字母本来就该由候选文本给出，不能按普通英文字符再拼一遍；返回小写后的原文串。
    /// 整句的拼音音节与英文词同样要盖住原样输入的全部字母（`nidediannaoRun` → `你的电脑Run`）。
    fn literal_candidate_input(&self, candidate: &Candidate) -> Option<String> {
        if !self.composition.has_literals() {
            return None;
        }
        let typed: String = self
            .composition
            .typed_scope()
            .chars()
            .filter(|character| *character != '\'')
            .map(|character| character.to_ascii_lowercase())
            .collect();
        match candidate.kind {
            CandidateKind::Chinese | CandidateKind::Sentence => {
                cloudime_dictionary::syllables_match(&typed, &candidate.syllables).then_some(typed)
            }
            // 英文候选（精确词 / 补全 / 纠错）都是按带字面量的原样输入查出来的，文本里已包含
            // 那些字母；整段吃掉即可，不能再把字面量当前缀拼一遍。
            CandidateKind::English => (!typed.is_empty()).then_some(typed),
            _ => None,
        }
    }

    /// 候选消耗多少作用域字节，以及按输入串记学习用的键（候选覆盖的那段全拼字母）。
    /// 纠错读法按纠正后的拼音算，再按那处编辑换算回原串。
    pub(super) fn consumed_by(&self, candidate: &Candidate) -> (usize, String) {
        let keys = self.composition.scope();
        // z 模式是临时拼音：只把候选覆盖的那几个音节移出缓冲区，剩下的拼音接着匹配
        // （`zyun'duo'shu'ru'fa` 选 云朵 只吃 `zyun'duo`，`shu'ru'fa` 留在缓冲区）。
        // 第一次选中时作用域还带着前导 `z`，之后的续拼音没有；按有没有前缀分别算偏移。
        if self.shape_z_mode() {
            let (pinyin, offset) = match keys.strip_prefix('z') {
                Some(rest) => (rest, 1),
                None => (keys, 0),
            };
            let consumed = match self.correction_reading_for(pinyin, &candidate.syllables) {
                Some(correction) => correction
                    .edit
                    .to_original(
                        self.align(&correction.corrected, &candidate.syllables)
                            .consumed,
                    )
                    .min(pinyin.len()),
                None => self.align(pinyin, &candidate.syllables).consumed,
            };
            if consumed == 0 {
                return self.whole_scope();
            }
            // 学习用的键用拼音那段（不带 `z`），跟普通拼音一致
            return (offset + consumed, choice_key(pinyin, consumed));
        }
        // 五笔逐字输入模式：每次只吃掉当前单字码段（含 `;` 空码，分隔用的 `'` 由 select_prefix 一并跳过）。
        if self.character_input
            && self
                .shape
                .as_ref()
                .is_some_and(crate::shape::Table::supports_character_input)
        {
            let keys = self.composition.scope();
            if let Some(segment) = super::shape_character_segment(keys) {
                return (segment.consumed.min(keys.len()), segment.code);
            }
        }
        // 纯形码：候选覆盖整段编码（声笔的 `'` / 标点不能交给拼音的 `align` 按分隔符切）。
        if self.shape.is_some() {
            return self.whole_scope();
        }
        // 双键拼音：敲的不是拼音本身（`vhgo` → `zhong'guo`），按「两键一个音节（+ 辅助码）」
        // 把候选的音节数换算回按键字节数 —— 否则选完候选，拼音串里原来那些按键还留着。
        // 候选**末音节只按了第一个键**时（`yzd` 的「云朵」：`d` 是「朵」的声母）按键也还没按全，
        // `typed_covered` 把这半个音节的键也算上；落到下面全拼那套（拿按键当拼音去对齐）
        // 只会吃掉一两个键，拼音串里会残留半截按键。
        if let Some(table) = &self.shuangpin {
            // 候选的音节数**按键覆盖不了**时（整句里带「少敲」变体：`buesy` 出 4 个音节的「不受影响」，
            // 5 个键怎么也算不出 4 个音节）：它必然是按**整段**读出来的，整段吃掉 ——
            // 不然 `typed_covered` 返回 0，选完候选拼音串原样留着（`不受影响buesy`）。
            // 覆盖得了就按它那几个音节换算按键数（`vhdo` 选 云朵 只吃 4 个键，剩下的接着打）。
            let typed = self.composition.typed_scope();
            let covered = table
                .typed_span_for_syllables(&typed, &candidate.syllables)
                .filter(|covered| *covered > 0)
                .unwrap_or_else(|| table.typed_covered(&typed, candidate.syllables.len()));
            if covered == 0 {
                return self.whole_scope();
            }
            let consumed = covered.min(keys.len());
            return (consumed, choice_key(keys, consumed));
        }
        let consumed = match self.correction_reading_for(keys, &candidate.syllables) {
            Some(correction) => correction
                .edit
                .to_original(
                    self.align(&correction.corrected, &candidate.syllables)
                        .consumed,
                )
                .min(keys.len()),
            None => self.align(keys, &candidate.syllables).consumed,
        };
        (consumed, choice_key(keys, consumed))
    }

    /// 候选的音节逐个对到输入上：每个音节按原样 / 规范写法、模糊音或敲错变体（长的在前）、没打完的前缀消耗输入，
    /// 先找能把**每个音节都对上**的对齐（带回溯：`pingyin` 对 拼音 时 `pin` 原样只吃三个字母会剩下 `gyin`，
    /// 退回来按敲错变体 `ping` → `pin` 吃四个），找不到才退回逐个贪心对、对不上的地方停下。
    pub(super) fn align(&self, input: &str, syllables: &[String]) -> Alignment {
        let mut typos = Vec::new();
        self.align_full(input, 0, syllables, &mut typos)
            .unwrap_or_else(|| self.align_greedy(input, syllables))
    }

    /// 从 `pos` 起把剩下的音节全对上的第一种对齐（按每步的优先级深度优先）；对不上返回 `None`。
    fn align_full(
        &self,
        input: &str,
        pos: usize,
        syllables: &[String],
        typos: &mut Vec<(String, String)>,
    ) -> Option<Alignment> {
        let Some((syllable, remaining)) = syllables.split_first() else {
            return Some(Alignment {
                consumed: pos,
                typos: typos.clone(),
            });
        };
        let (rest, start) = self.rest_at(input, pos);
        for (len, typo) in self.syllable_steps(rest, syllable) {
            // 消耗完输入后还有音节没对：不算全对上（候选比敲的长）
            if start + len == input.len() && !remaining.is_empty() {
                continue;
            }
            if typo {
                typos.push((rest[..len].to_owned(), syllable.clone()));
            }
            let found = self.align_full(input, start + len, remaining, typos);
            if typo {
                typos.pop();
            }
            if found.is_some() {
                return found;
            }
        }
        None
    }

    /// 逐个贪心对：每个音节取第一种能对上的消耗，都对不上就取公共前缀，公共前缀也没有就停。
    fn align_greedy(&self, input: &str, syllables: &[String]) -> Alignment {
        let mut alignment = Alignment::default();
        let mut pos = 0;
        for syllable in syllables {
            let (rest, start) = self.rest_at(input, pos);
            if let Some((len, typo)) = self.syllable_steps(rest, syllable).into_iter().next() {
                if typo {
                    alignment
                        .typos
                        .push((rest[..len].to_owned(), syllable.clone()));
                }
                pos = start + len;
                continue;
            }
            let common = syllable
                .bytes()
                .zip(rest.bytes())
                .take_while(|(a, b)| a == b)
                .count();
            if common == 0 {
                break;
            }
            pos = start + common;
        }
        alignment.consumed = pos;
        alignment
    }

    /// `pos` 处这个音节能看到的输入段（到下一个 `'` 为止）与它的起点（跳过开头的 `'`）。
    fn rest_at<'a>(&self, input: &'a str, pos: usize) -> (&'a str, usize) {
        let start = if pos > 0 && input[pos..].starts_with('\'') {
            pos + 1
        } else {
            pos
        };
        let rest = &input[start..];
        let rest = &rest[..rest.find('\'').unwrap_or(rest.len())];
        (rest, start)
    }

    /// 一个音节可以怎么消耗输入段 `rest`：(消耗字节数, 是否靠敲错变体)，按优先级排：
    /// 原样或规范写法（`lue` / `lve`）、没打完的前缀、整段命中模糊音或敲错变体、原样写法覆盖段落开头、
    /// 其余模糊音或敲错变体（长的在前）。
    fn syllable_steps(&self, rest: &str, syllable: &str) -> Vec<(usize, bool)> {
        let mut steps = Vec::new();
        // 词库音节是 `v` 写法（`yvn` / `jve`），键盘敲的是 `yun` / `jue`：两种写法都要认。
        // 只按 `v` 写法比会让 `yunn`（`yun` 多敲一个 n）既对不上原样，也进不了敲错变体表。
        let keyboard = cloudime_dictionary::standard_syllable(syllable);
        let exact = rest.get(..syllable.len()).is_some_and(|typed| {
            [syllable, keyboard].iter().any(|form| {
                typed == *form
                    || cloudime_dictionary::canonical_syllable(typed)
                        == cloudime_dictionary::canonical_syllable(form)
            })
        });
        let exact_whole = exact && rest.len() == syllable.len();
        if exact_whole {
            steps.push((syllable.len(), false));
        }
        // 没打完排在变体前面：`shijia` 选 时间 是 jian 没敲完，不是把 jian 敲成了 jia
        if !rest.is_empty()
            && rest.len() < syllable.len()
            && [syllable, keyboard]
                .iter()
                .any(|form| form.starts_with(rest))
        {
            steps.push((rest.len(), false));
        }
        // 整段本身是模糊音 / 敲错变体时排在同长度前缀原样匹配之前：
        // `jin'jing` 的 `jing` 是 `jin` 的 in/ing 模糊写法，要整个吃掉，不能先按 `jin` 吃掉三个字母留下 `g`。
        let mut whole_variant = false;
        if rest.len() > syllable.len() && rest.len() <= parser::MAX_SYLLABLE_LEN {
            if [syllable, keyboard]
                .iter()
                .any(|form| self.fuzzy.is_variant(rest, form))
            {
                steps.push((rest.len(), false));
                whole_variant = true;
            } else if [syllable, keyboard]
                .iter()
                .any(|form| typo::is_variant(rest, form))
            {
                steps.push((rest.len(), true));
                whole_variant = true;
            }
        }
        // 原样写法只覆盖段落开头（输入段里还有下一个音节的字母）排在变体后面；
        // 但整段已按模糊音 / 敲错变体吃掉时这里不会再留下尾巴。
        if exact && !exact_whole {
            steps.push((syllable.len(), false));
        }
        for len in (1..=rest.len().min(parser::MAX_SYLLABLE_LEN)).rev() {
            if exact && len == syllable.len() {
                continue;
            }
            if whole_variant && len == rest.len() {
                continue;
            }
            let typed = &rest[..len];
            if [syllable, keyboard]
                .iter()
                .any(|form| self.fuzzy.is_variant(typed, form))
            {
                steps.push((len, false));
            } else if [syllable, keyboard]
                .iter()
                .any(|form| typo::is_variant(typed, form))
            {
                steps.push((len, true));
            }
        }
        steps
    }

    /// 整段作用域对应的候选（英文词、云端词、快捷候选）：吃掉全部键，学习键是整段全拼。
    pub(super) fn whole_scope(&self) -> (usize, String) {
        let keys = self.composition.scope();
        (keys.len(), choice_key(keys, keys.len()))
    }

    /// 一个中文词上屏了：记 `times` 份转移、推进链；`auto_word` 为真（用户自己选的词）时，
    /// 紧接着上一个词、合起来词库里没有、且这条接续记够次数还自动造词。
    /// 返回这次 `try_auto_word` 处理过的合成词（学习或复用），供 [`Self::finish_buffer`] 去重。
    pub(super) fn record_word(
        &mut self,
        text: &str,
        syllables: &[String],
        times: u32,
        auto_word: bool,
        buffer_left: bool,
    ) -> Option<String> {
        // 学习用的上文不跨组句（见 `CommitChain::learn_context`）。
        let context = self.chain.learn_context();
        self.learner.record_transition(context, text, times);
        self.recording.push(Transition::new(context, text, times));
        let handled = if auto_word {
            let same_buffer = self.chain.same_buffer();
            let threshold = if same_buffer {
                AUTO_WORD_THRESHOLD_SAME_BUFFER
            } else {
                AUTO_WORD_THRESHOLD
            };
            self.try_auto_word(text, syllables, threshold, !same_buffer)
        } else {
            None
        };
        self.chain.advance(text, syllables, buffer_left);
        handled
    }

    /// 上一个词 + 这个词合成用户词的条件见 [`AUTO_WORD_THRESHOLD`]；`auto` 区分跨段系统自动造词与同段手动拼词。
    /// 已经有自造词时记一次复用（权重涨、自动词转正），返回处理过的合成词文本。
    pub(super) fn try_auto_word(
        &mut self,
        text: &str,
        syllables: &[String],
        threshold: u32,
        auto: bool,
    ) -> Option<String> {
        let previous = self.chain.previous().map(str::to_owned)?;
        let joined = format!("{previous}{text}");
        let chars = joined.chars().count();
        let mut joined_syllables = self.chain.previous_syllables().to_vec();
        joined_syllables.extend(syllables.iter().cloned());
        if chars > AUTO_WORD_MAX_CHARS || chars != joined_syllables.len() {
            return None;
        }
        // 这条转移刚记过，计数已含本次；阈值按「选了几次」算，计数是按份记的
        let seen = self
            .learner
            .user_ngram()
            .map_or(0, |b| b.pair(Some(&previous), text));
        if seen < threshold * EXPLICIT_TRANSITION_WEIGHT {
            return None;
        }
        let candidate = Candidate {
            text: joined,
            display: None,
            kind: CandidateKind::Chinese,
            syllables: joined_syllables,
            reading: None,
            auxiliary: None,
            auxiliary_typed: None,
            syllable_correction: None,
        };
        if self.knows_word(&candidate) {
            // 分两段打的已有自造词同样算复用一次，不然跨段反复输入永远停在低权重。
            self.learner.reuse_user_word(&candidate.text);
            return Some(candidate.text);
        }
        tracing::debug!(text = %candidate.text, auto, "自动造词");
        let weight = self.initial_user_weight(&candidate.text, &candidate.syllables);
        if auto {
            self.learner
                .learn_auto_word(&candidate.text, &candidate.syllables, weight);
        } else {
            self.learner
                .learn_word(&candidate.text, &candidate.syllables, weight);
        }
        Some(candidate.text)
    }

    /// 自造词的初始权重：各字在词库里的词频最大值（查不到的字按 1 算）。
    /// 「每个字的权重」取的是该字在词库里的静态词频（见 `docs/notes/crate-notes.md`）。
    pub(super) fn initial_user_weight(&self, text: &str, syllables: &[String]) -> f64 {
        let dictionaries = self.all_dictionaries();
        let mut max = 1.0f64;
        for (index, ch) in text.chars().enumerate() {
            let Some(syllable) = syllables.get(index) else {
                break;
            };
            let frequency = dictionaries
                .iter()
                .flat_map(|dictionary| {
                    dictionary.lookup(&[cloudime_dictionary::canonical_syllable(syllable)], false)
                })
                .filter(|hit| hit.exact && hit.text.chars().eq(std::iter::once(ch)))
                .map(|hit| hit.frequency)
                .max();
            if let Some(frequency) = frequency {
                max = max.max(f64::from(frequency));
            }
        }
        max
    }

    /// 逐字输入模式里选过字、整段即将上屏：把整段当作用户词处理。
    /// 词库里已有 → 按原有学习规则加重；没有 → 以 2000 为初始权重收进用户词库。
    /// Z 模式上屏的词语按当前方案的造词规则（五笔词组规则，或仓颉标准 / 速成的词码规则）加进形码用户词库；
    /// 码表里已有（能查到这个文字）就不重复造。权重用设置里的「Z 模式自动造词默认权重」。
    fn learn_z_mode_word(&mut self, text: &str) {
        if text.chars().count() < 2 {
            return;
        }
        let Some(codes) = (|| {
            let table = self.shape.as_ref()?;
            if table.code_of(text).is_some() {
                return None;
            }
            if table.cangjie() {
                Some(table.encode_cangjie_phrase(text))
            } else {
                table.word_code(text).map(|code| vec![code])
            }
        })() else {
            return;
        };
        let weight = f64::from(self.shape_z_auto_learn_weight);
        for code in codes {
            self.learner.learn_shape_word(&code, text, weight);
        }
    }

    fn create_character_word(&mut self) {
        let text = self.composition.selected_text();
        if text.is_empty() {
            return;
        }
        // 五笔逐字输入模式逐字选出的整段：按单字码拼出五笔词组码，收进形码用户词库。
        if let Some(table) = &self.shape {
            if !self.character_input
                || !table.supports_character_input()
                || text.chars().count() < 2
                || table.code_of(&text).is_some()
            {
                return;
            }
            let Some(code) = table.word_code(&text) else {
                return;
            };
            let weight = f64::from(self.shape_z_auto_learn_weight);
            tracing::debug!(code = %code, text = %text, weight, "逐字输入模式上屏前造形码词");
            self.learner.learn_shape_word(&code, &text, weight);
            return;
        }
        let pinyin = self.composition.selected_pinyin();
        if pinyin.is_empty() {
            return;
        }
        let syllables = character_word_syllables(&text, &pinyin, self.use_jian_pin);
        if syllables.is_empty() {
            return;
        }
        let candidate = Candidate {
            text: text.clone(),
            display: None,
            kind: CandidateKind::Chinese,
            syllables,
            reading: None,
            auxiliary: None,
            auxiliary_typed: None,
            syllable_correction: None,
        };
        let input = pinyin.replace('\'', "");
        if self.knows_word(&candidate) {
            self.learner.record(&candidate);
            self.record_choice_with_reading(&input, &text, &candidate.syllables);
        } else {
            tracing::debug!(text = %text, "逐字输入模式上屏前造词");
            self.learner.learn_word(&text, &candidate.syllables, 2000.0);
        }
    }

    /// V 模式取名的完整人名上屏：按姓氏 / 名字表还原读音，收进用户自造词库。
    fn create_name_word(&mut self, text: &str) {
        let Some(syllables) = self.name_pinyin(text) else {
            tracing::debug!(text, "取名读音还原不出来，不造词");
            return;
        };
        if syllables.is_empty() {
            return;
        }
        let weight = self.initial_user_weight(text, &syllables);
        tracing::debug!(text = %text, "V 模式取名收进用户自造词库");
        self.learner.learn_word(text, &syllables, weight);
    }

    /// 主词库或用户词里是否已有这个词（同音节）。
    pub(super) fn knows_word(&self, candidate: &Candidate) -> bool {
        let syllables: Vec<&str> = candidate.syllables.iter().map(String::as_str).collect();
        if syllables.is_empty() {
            return true;
        }
        let known = |dictionary: &Dictionary| {
            dictionary
                .lookup(&syllables, false)
                .iter()
                .any(|hit| hit.exact && hit.text == candidate.text)
        };
        self.all_dictionaries().into_iter().any(known)
    }
}

/// 逐字输入模式造词的读音：中文按拼音音节，连续大写英文整体当一个读音单位（`去唱K吧` →
/// `qu` / `chang` / `K` / `ba`），其他 ASCII 标点各自一个单位。
fn character_word_syllables(text: &str, pinyin: &str, use_jian_pin: bool) -> Vec<String> {
    let syllables: Vec<String> = segment_longest_prefix(pinyin, use_jian_pin)
        .ok()
        .and_then(|(segmentations, _)| {
            segmentations.first().map(|segmentation| {
                segmentation
                    .syllables
                    .iter()
                    .map(|syllable| syllable.text.clone())
                    .collect()
            })
        })
        .unwrap_or_default();
    let mut units = Vec::new();
    let mut index = 0;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c.is_ascii_alphabetic() {
            let mut run = String::from(c);
            while let Some(next) = chars.peek().copied().filter(char::is_ascii_alphabetic) {
                run.push(next);
                chars.next();
            }
            units.push(run);
        } else if c.is_ascii() {
            units.push(c.to_string());
        } else if let Some(syllable) = syllables.get(index) {
            units.push(syllable.clone());
            index += 1;
        } else {
            units.push(c.to_string());
        }
    }
    units
}

/// 整句路径上的词是英文词（`woxiangxuehaorust` 的 rust）：不是占位音节、全是字母。
fn is_english_word(word: &sentence::SentenceWord) -> bool {
    !word.placeholder && !word.text.is_empty() && word.text.bytes().all(|b| b.is_ascii_alphabetic())
}

/// 删掉重打的键串算不算「同一段拼音打错了」：都够长、不相等、编辑距离不超过 [`RETYPE_MAX_EDITS`]。
/// 差得更多的是在改别的内容，不算。
fn is_retyped(before: &str, after: &str) -> bool {
    before.len() >= RETYPE_MIN_LETTERS
        && after.len() >= RETYPE_MIN_LETTERS
        && before != after
        && edit_distance(before, after) <= RETYPE_MAX_EDITS
}

/// 跨上屏重打的键串最少几个字母才算数。
const RETYPE_MIN_LETTERS: usize = 3;

/// 跨上屏重打最多差几处编辑。
const RETYPE_MAX_EDITS: usize = 2;

/// Levenshtein 编辑距离（按字节，键串都是 ASCII）。
fn edit_distance(a: &str, b: &str) -> usize {
    let a = a.as_bytes();
    let b = b.as_bytes();
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    let mut current = vec![0; b.len() + 1];
    for (i, &ca) in a.iter().enumerate() {
        current[0] = i + 1;
        for (j, &cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            current[j + 1] = (previous[j] + cost)
                .min(previous[j + 1] + 1)
                .min(current[j] + 1);
        }
        std::mem::swap(&mut previous, &mut current);
    }
    previous[b.len()]
}
