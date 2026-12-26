//! 学习与统计的挂钩：词汇曝光、输入统计、输入日志、删候选、定时落盘。

use super::Engine;
use super::input_log::{CommitEntry, InputLogEntry, InputLogger, InputSource, LOGGED_CANDIDATES};
use super::statistics::Usage;
use crate::candidate::{Candidate, CandidateKind};
use crate::sentence;

mod forgotten;
mod learner;
mod muted;

pub use forgotten::Forgotten;
pub use learner::{Learner, NoLearner, SkippedDelta};
pub(super) use muted::MutedLearner;

impl Engine {
    /// 记一次选择：输入串键之外再按候选完整拼音记一份（如 `wod` / `wode` 共享 `wo de`），
    /// 返回额外记下的完整拼音键，撤销时一并退回。
    pub(super) fn record_choice_with_reading(
        &mut self,
        input: &str,
        text: &str,
        syllables: &[String],
    ) -> Option<String> {
        self.learner.record_choice(input, text);
        let reading = super::reading_choice_key(syllables).filter(|key| key != input);
        if let Some(key) = &reading {
            self.learner.record_choice(key, text);
        }
        reading
    }

    /// 同一输入串与候选完整拼音两个键里的选择次数取最大。
    pub(super) fn choice_weight_with_reading(
        &self,
        input: &str,
        text: &str,
        reading: Option<&str>,
    ) -> u32 {
        let typed = self.learner.choice_weight(input, text);
        reading.filter(|key| *key != input).map_or(typed, |key| {
            typed.max(self.learner.choice_weight(key, text))
        })
    }

    /// 壳画完候选窗口后告知当前页上的候选：页上的词在用户上屏那一刻记成「看到过」（[`super::vocabulary::VocabularyTracker`]）。
    /// 每次重画都换掉上一页，逐键刷新时一闪而过的候选不算；窗口收起时传空。
    pub fn note_displayed<'a>(&mut self, candidates: impl IntoIterator<Item = &'a Candidate>) {
        self.displayed.clear();
        if !self.recording_vocabulary() {
            return;
        }
        for candidate in candidates {
            if matches!(candidate.kind, CandidateKind::Chinese)
                && !self.displayed.contains(&candidate.text)
            {
                self.displayed.push(candidate.text.clone());
            }
        }
    }

    /// 现在要不要往生词本记录（私密输入或关掉生词本开关时不记）。
    pub(super) fn recording_vocabulary(&self) -> bool {
        !self.private && self.vocabulary_enabled
    }

    /// 上屏了：当前页上的词都算看到过一轮。
    pub(super) fn record_exposures(&mut self) {
        if !self.recording_vocabulary() {
            // 私密输入或关掉生词本期间不能污染词汇记录；同时丢掉暂存页，避免之后恢复普通输入时补记。
            self.displayed.clear();
            return;
        }
        for word in std::mem::take(&mut self.displayed) {
            self.vocabulary.record_exposure(&word);
        }
    }

    /// 往输入统计记一次上屏：汉字与英文词按文字数，中文词数按来源定（选一个词算一个，整句按语言模型切出来的词数，
    /// 切不了就按字数）。`english_word` 是原样上屏的字母串算不算一个英文词（拼音回车不算）。
    pub(super) fn meter_commit(&mut self, text: &str, source: InputSource, english_word: bool) {
        let mut usage = Usage::of_text(text);
        usage.words = match source {
            InputSource::Word => 1,
            InputSource::Sentence => sentence::segment_text(text, &*self.language_model)
                .map_or(usage.hanzi, |clauses| {
                    clauses.iter().map(|words| words.len() as u64).sum()
                }),
            InputSource::English
            | InputSource::Custom
            | InputSource::Shortcut
            | InputSource::Translation
            | InputSource::Raw => 0,
        };
        if source == InputSource::Raw && !english_word {
            usage.english_words = 0;
        }
        self.meter.record(usage);
    }

    /// 往输入日志记一次上屏。`keys` 是这次消耗掉的原始键，`index` 从上一次查询的候选里找。
    /// 攒着的直通字符先写出去（顺序要对）；这段组句里退格过且最终键串变了，紧跟着记一条 `retype`。
    pub(super) fn log_commit(&mut self, keys: &str, text: &str, source: InputSource) -> u64 {
        self.record_exposures();
        self.flush_passthrough();
        self.log_sequence += 1;
        let snapshot = self.last_query.borrow().clone().unwrap_or_default();
        let index = snapshot.candidates.iter().position(|c| c == text);
        let ms = self
            .composition_started
            .map_or(0, |started| started.elapsed().as_millis() as u64);
        self.logger.record(InputLogEntry::Commit(CommitEntry {
            id: self.log_sequence,
            scope: snapshot.scope,
            keys: keys.to_owned(),
            pinyin: snapshot.pinyin,
            corrected: snapshot.corrected,
            text: text.to_owned(),
            source,
            index,
            top: snapshot
                .candidates
                .into_iter()
                .take(LOGGED_CANDIDATES)
                .collect(),
            english: self.english_mode,
            rescored: snapshot.rescored,
            app: self.application.clone(),
            pages: self.page_turns,
            ms,
        }));
        self.committed_since_break = true;
        self.page_turns = 0;
        if let Some(before) = self.retype_snapshot.take() {
            let after = self.composition.scope();
            if before != after {
                self.logger.record(InputLogEntry::Retype {
                    before,
                    after: after.to_owned(),
                    of: self.log_sequence,
                });
            }
        }
        self.log_sequence
    }

    /// 用户要求删掉一个候选（修饰键 + 数字）：中文词交给 Learner 删用户词、清学习；英文词删个人英文词；
    /// 整句与快捷候选没什么可删。删完缓存作废，它也不再当下一个词的上文。
    pub fn forget(&mut self, candidate: &Candidate) -> Forgotten {
        let mut candidate_owned = candidate.clone();
        if self.traditional
            && let Some(simp) = self.traditional_map.borrow().get(&candidate_owned.text)
        {
            candidate_owned.text = simp.clone();
        }
        let candidate = &candidate_owned;
        let forgotten = match candidate.kind {
            CandidateKind::Chinese => self.learner.forget(&candidate.text),
            CandidateKind::English => Forgotten {
                user_word: self.learner.forget_english(&candidate.text),
                learning: false,
            },
            CandidateKind::Sentence | CandidateKind::Shortcut | CandidateKind::Custom => {
                Forgotten::default()
            }
        };
        if !forgotten.is_nothing() {
            self.forget_span_cache();
            if self.chain.mentions(&candidate.text) {
                self.chain.reset();
            }
            self.recent_commits.retain(|c| c.text != candidate.text);
            tracing::debug!(text = %candidate.text, ?forgotten, "删除候选");
        }
        forgotten
    }

    /// 清空全部个人学习数据（词频 / 用户词 / 自造词 / 选择记录 / n-gram / 敲错表 / 个人英文词 / 形码用户词、
    /// 输入统计与生词本），并清掉只活在本段会话里的记忆；不影响短语、脚本、配置与输入日志。
    pub fn reset_learning(&mut self) {
        self.learner.reset_learning();
        self.meter.reset();
        self.vocabulary.reset();
        self.displayed.clear();
        self.recent_commits.clear();
        self.recording.clear();
        self.chain.reset();
        self.history.clear();
        self.traditional_map.borrow_mut().clear();
        self.last_query.borrow_mut().take();
        self.forget_span_cache();
    }

    /// 把学习数据与输入日志落盘。壳在停用输入法时调，激活期间也可以定时调（进程被杀时少丢）：
    /// 落盘不改学习状态，所以不像 [`Self::learner_mut`] 那样作废格子缓存。
    pub fn flush_learning(&mut self) {
        self.learner.flush();
        self.logger.flush();
        self.meter.flush();
        self.vocabulary.flush();
    }

    /// 词库 / 用户词 / 学习数据变了，整句格子候选全部作废。
    pub(super) fn forget_span_cache(&self) {
        self.span_cache.borrow_mut().clear();
    }
}
