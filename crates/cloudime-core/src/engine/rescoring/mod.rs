//! 神经重打分：整句转换的前几条路径交给字级模型（[`SentenceScorer`]）再排一次。
//!
//! 打分有两种接法：同步的（[`Engine::with_sentence_scorer`]，查询里当场打，CLI 评测用）和异步的
//! （[`Engine::with_async_sentence_scorer`]，后台线程；壳里用）。两种都经过一张「前文 + 文本 → 神经分」的缓存
//! （[`NeuralCache`]）：同步时缺的分当场补进去，异步时缺的先记下来，壳在用户停顿后调 [`Engine::request_rescoring`]
//! 一次送去后台，[`Engine::poll_rescoring`] 收到结果后再查一次，这时全部路径的分都在缓存里，排序自然换成重排后的。
//! 按键回调永远不等模型：先按词级模型出候选，模型的意见晚几十毫秒到。

mod cache;
mod wake;
mod worker;

#[cfg(test)]
mod tests;

use std::time::Duration;

use super::*;

pub(crate) use cache::NeuralCache;
pub use wake::Wake;
pub(crate) use wake::WakeSlot;
pub(crate) use worker::RescoreWorker;

/// 本地整句 / 选词模型停键后的防抖时长（全平台桌面壳共用唯一事实源）：
/// 要短到停键后很快换好首选，又要让连着敲（键间隔百来毫秒）时两轮在下一键前算完、不排队；
/// 后台线程排队时只算最新一条，敲得再快也不会越积越多。
pub const RESCORE_DEBOUNCE: Duration = Duration::from_millis(30);

/// 本地模型兜底轮询间隔：后台线程算完会通过 [`Wake`] 立即叫醒壳，轮询只在唤醒未触发时兜底。
pub const RESCORE_POLL_INTERVAL: Duration = Duration::from_millis(20);

/// 本地模型单轮最长等待时长；后台线程异常卡住时兜底收手。
pub const RESCORE_MAX_WAIT: Duration = Duration::from_secs(2);

impl Engine {
    /// 接了重打分器（同步或异步）。
    pub fn has_sentence_scorer(&self) -> bool {
        self.sentence_scorer.is_some()
            || self.rescorer.as_ref().is_some_and(RescoreWorker::is_alive)
    }

    /// 整句打分器只在这么多音节以上的输入才用；`0` = 一直用。
    /// 混合档把它设成 9：短输入只走知意，长输入才两个模型一起用。
    pub fn set_sentence_scorer_min_syllables(&mut self, syllables: usize) {
        self.sentence_scorer_min_syllables = syllables;
    }

    /// 这次输入要不要跑整句打分器（接了，且音节数够）。
    pub(super) fn sentence_scorer_applies(&self, syllables: usize) -> bool {
        self.has_sentence_scorer() && syllables >= self.sentence_scorer_min_syllables
    }

    /// 双拼按**实际按键长度**折算音节数（两键一音节）：简拼一键一音节不应比完整双拼更早
    /// 跨过混合档的门槛；全键拼音照旧按音节数。
    pub(super) fn sentence_scorer_applies_patterns(
        &self,
        patterns: &[cloudime_dictionary::SyllablePattern<'_>],
    ) -> bool {
        let syllables = if self.shuangpin.is_some() {
            let keys = self.composition.scope();
            let count = keys
                .chars()
                .filter(|key| key.is_ascii_lowercase() || *key == ';')
                .count();
            count.div_ceil(2).max(1)
        } else {
            patterns.len()
        };
        self.sentence_scorer_applies(syllables)
    }

    /// 整句后台线程还有任务没收回。
    fn sentence_in_flight(&self) -> bool {
        self.rescorer
            .as_ref()
            .is_some_and(|worker| worker.latest() > self.sentence_done.get())
    }

    /// 给模型看的前文：壳给了应用里的光标前文就用它（[`Self::set_rescoring_context`]），
    /// 否则用本会话最近上屏的字符；长度按 `neural_context` 截。
    pub(super) fn rescoring_context(&self) -> String {
        if self.neural_context == 0 {
            return String::new();
        }
        match &self.rescoring_before {
            Some(before) => take_last_chars(before, self.neural_context),
            None => self.history.recent(self.neural_context).to_owned(),
        }
    }

    /// 壳告知应用里光标前的文本（每次查询前给；应用给不出就 `None`，退回本会话历史）。
    pub fn set_rescoring_context(&mut self, before: Option<String>) {
        self.rescoring_before = before;
    }

    /// 把几条整句路径按「路径分 + λ·(神经分 − 静态分)」重排。缓存里缺分的：同步打分器当场补，异步的先记下等壳来取；
    /// 有任何一条没分就不动顺序（半截重排比不重排还糟）。
    pub(super) fn rescore_paths(&self, paths: &mut [Conversion]) {
        if paths.len() < 2 || !self.has_sentence_scorer() {
            return;
        }
        let context = self.rescoring_context();
        let mut cache = self.neural_cache.borrow_mut();
        cache.ensure_context(&context);
        let mut missing: Vec<String> = Vec::new();
        for path in paths.iter() {
            if cache.get(&path.text).is_none() && !missing.contains(&path.text) {
                missing.push(path.text.clone());
            }
        }
        if !missing.is_empty() {
            match &self.sentence_scorer {
                Some(scorer) => {
                    let texts: Vec<&str> = missing.iter().map(String::as_str).collect();
                    let scores = scorer.score(&context, &texts);
                    if scores.len() != texts.len() {
                        return;
                    }
                    for (text, score) in texts.iter().zip(scores) {
                        cache.insert(text, score);
                    }
                }
                None => {
                    for text in &missing {
                        cache.want(text);
                    }
                    return;
                }
            }
        }
        let lambda = self.neural_weight;
        for path in paths.iter_mut() {
            let neural = cache.get(&path.text).expect("filled above");
            let mut delta = lambda * (neural - path.static_score);
            // 带纠正代价的路径不让模型再加分：纠正该不该赢由静态模型定（`meiganxi` → 没关系 就是这么赢的），
            // 模型只负责在同等代价的路径之间挑。否则一条「多敲一个键」凑出来的路径一旦被个人数据抬近，
            // 模型随手再加几分就翻到零代价的正确路径前面（2026-11-11「应该是和羊」压过「应该是这样」）。
            if path.penalty > 0.0 {
                delta = delta.min(0.0);
            }
            path.score += delta;
            path.neural_factor = crate::ranking::clamp_factor(delta.exp());
        }
        paths.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        self.last_rescored.set(true);
    }

    /// 还有新路径要打、有字要出（不含已经在后台算的）。
    pub fn rescoring_pending(&self) -> bool {
        self.choice_pending() || self.rescorer.is_some() && self.neural_cache.borrow().has_wanted()
    }

    /// 后台线程还有任务没收回。混合档两个线程可能先后回来，壳要等两边都收完再停轮询。
    pub fn rescoring_in_flight(&self) -> bool {
        self.choice_in_flight() || self.sentence_in_flight()
    }

    /// 把攒着的文本送去后台打分。没接异步打分器或没什么要打的返回 `false`。
    pub fn request_rescoring(&mut self) -> bool {
        let chose = self.request_choice();
        let Some(worker) = &self.rescorer else {
            return chose;
        };
        let mut cache = self.neural_cache.borrow_mut();
        let wanted = cache.take_wanted();
        if wanted.is_empty() {
            return chose;
        }
        tracing::debug!(texts = wanted.len(), "神经重打分请求");
        worker.submit(cache.context().to_owned(), wanted);
        true
    }

    /// 收后台打好的分。有新分进了缓存返回 `true`，壳该重新 [`Self::query`] 一次；前文已经变了的结果丢掉。
    pub fn poll_rescoring(&mut self) -> bool {
        let mut updated = self.poll_choice();
        let Some(worker) = &self.rescorer else {
            return updated;
        };
        while let Some(scored) = worker.poll() {
            // 先记收到的序号：就算前文变了、这份结果作废，这个任务也算收过了。
            self.sentence_done
                .set(self.sentence_done.get().max(scored.serial));
            let mut cache = self.neural_cache.borrow_mut();
            if scored.context != cache.context() || scored.scores.len() != scored.texts.len() {
                continue;
            }
            for (text, score) in scored.texts.iter().zip(scored.scores) {
                cache.insert(text, score);
            }
            updated = true;
        }
        updated
    }
}
