//! `Learner` trait 的实现：Engine 上屏 / 撤销 / 删候选时调进来的记账。

use super::*;
use cloudime_core::SkippedDelta;

impl FrequencyLearner {
    /// 用户词库里 `text` 又用了一次：重选次数 +1、重建小词库；未转正的自动词复用满阈值就转正，
    /// 旧库里只存过截断权重（`base <= AUTO_WORD_MAX_WEIGHT`）的补到正常自造词起点。
    fn bump_bank_word(&mut self, text: &str) -> bool {
        let promoted = {
            let Some(word) = self.bank.get_mut(text) else {
                return false;
            };
            word.grow();
            if word.auto && word.repeats >= user_word_bank::AUTO_WORD_PROMOTION_REPEATS {
                word.auto = false;
                if word.base <= user_word_bank::AUTO_WORD_MAX_WEIGHT {
                    word.base = user_word_bank::PROMOTED_AUTO_WORD_WEIGHT;
                }
                true
            } else {
                false
            }
        };
        self.bank_dirty = true;
        self.rebuild_bank();
        if promoted {
            tracing::debug!(
                text,
                "自动造词复用满 {} 次，转正为手动自造词",
                user_word_bank::AUTO_WORD_PROMOTION_REPEATS
            );
        }
        true
    }
}

impl Learner for FrequencyLearner {
    fn record(&mut self, candidate: &Candidate) {
        *self
            .counts
            .entry(count_key(&candidate.text).into_owned())
            .or_default() += 1;
        self.dirty = true;
        // 自造词每次重选涨一档；权重就写在用户词库的词频里，涨完要重建小词库。
        self.bump_bank_word(&candidate.text);
        tracing::debug!(text = %candidate.text, "记录用户选择");
    }

    fn weight(&self, text: &str) -> u32 {
        self.counts.get(&*count_key(text)).copied().unwrap_or(0)
    }

    fn rank_weight(&self, text: &str) -> f64 {
        // 自造词的权重已经写进用户词库的词频（见 `rebuild_words`），这里不再叠加
        if self.bank.contains_key(text) {
            return 1.0;
        }
        let count = self
            .counts
            .get(text)
            .copied()
            .unwrap_or(0)
            .min(MAX_GROWTH_COUNT);
        DICT_GROWTH.powi(i32::try_from(count).unwrap_or(i32::MAX))
    }

    fn record_choice(&mut self, input: &str, text: &str) {
        if input.is_empty() || text.is_empty() {
            return;
        }
        *self
            .choices
            .entry(input.to_owned())
            .or_default()
            .entry(text.to_owned())
            .or_default() += 1;
        self.choices_dirty = true;
        if self.choice_count() > MAX_CHOICE_ENTRIES {
            self.decay_choices();
        }
        tracing::debug!(input, text, "记录输入串下的选择");
    }

    fn choice_weight(&self, input: &str, text: &str) -> u32 {
        self.choices
            .get(input)
            .and_then(|texts| texts.get(text))
            .copied()
            .unwrap_or(0)
    }

    fn record_raw(&mut self, input: &str) {
        self.record_choice(input, RAW_MARK);
    }

    fn unrecord(&mut self, text: &str) {
        let key = count_key(text).into_owned();
        if let Some(count) = self.counts.get_mut(&key) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                self.counts.remove(&key);
            }
            self.dirty = true;
            tracing::debug!(text, "撤销用户选择");
        }
        // 自造词的权重存在库里，撤销要退回一档；词库词的 1.15^n 从 counts 推出来，上面减掉就回落了
        let shrank = if let Some(word) = self.bank.get_mut(text) {
            word.shrink();
            true
        } else {
            false
        };
        if shrank {
            self.bank_dirty = true;
            self.rebuild_bank();
        }
    }

    fn unrecord_choice(&mut self, input: &str, text: &str) {
        let Some(texts) = self.choices.get_mut(input) else {
            return;
        };
        if let Some(count) = texts.get_mut(text) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                texts.remove(text);
            }
            self.choices_dirty = true;
        }
        if texts.is_empty() {
            self.choices.remove(input);
        }
    }

    fn unrecord_transition(&mut self, context: Context<'_>, word: &str, times: u32) {
        self.ngram.unrecord(context, word, times);
        self.ngram_dirty = true;
    }

    fn raw_count(&self, input: &str) -> u32 {
        self.choice_weight(input, RAW_MARK)
    }

    fn learn_word(&mut self, text: &str, syllables: &[String], weight: f64) {
        if text.is_empty() || syllables.is_empty() {
            return;
        }
        let pinyin = syllables.join(" ");
        match self.bank.get_mut(text) {
            // 已经在库里：只更新拼音，别把权重打回初始值；手动造词会把自动词转正并补齐旧库的低权重
            Some(existing) => {
                existing.pinyin = pinyin;
                if existing.auto {
                    existing.auto = false;
                    if existing.base <= user_word_bank::AUTO_WORD_MAX_WEIGHT {
                        existing.base = existing
                            .base
                            .max(weight)
                            .max(user_word_bank::PROMOTED_AUTO_WORD_WEIGHT);
                    }
                }
            }
            None => {
                self.bank.insert(
                    text.to_owned(),
                    BankWord::new(WordLanguage::Chinese, pinyin, weight),
                );
            }
        }
        self.bank_dirty = true;
        self.rebuild_bank();
        tracing::debug!(text, weight, "记录自造词");
    }

    fn learn_auto_word(&mut self, text: &str, syllables: &[String], weight: f64) {
        if text.is_empty() || syllables.is_empty() {
            return;
        }
        // 已作为高意图用户词存在时不降级。
        if self.bank.get(text).is_some_and(|word| !word.auto) {
            return;
        }
        let pinyin = syllables.join(" ");
        let base = weight.clamp(1.0, user_word_bank::MAX_USER_WEIGHT);
        match self.bank.get_mut(text) {
            Some(existing) => {
                existing.pinyin = pinyin;
                // 旧库自动词只保存过压到 20 的权重；重新学到时补回真实初始权重，转正后才能恢复。
                existing.base = existing.base.max(base);
            }
            None => {
                self.bank.insert(
                    text.to_owned(),
                    BankWord::new_auto(WordLanguage::Chinese, pinyin, base),
                );
            }
        }
        self.bank_dirty = true;
        self.rebuild_bank();
        tracing::debug!(text, base, "记录低意图自动造词");
    }

    fn reuse_user_word(&mut self, text: &str) {
        if self.bump_bank_word(text) {
            tracing::debug!(text, "用户词复用，权重提升");
        }
    }

    fn is_auto_user_word(&self, text: &str) -> bool {
        self.bank.get(text).is_some_and(|word| word.auto)
    }

    fn has_user_word(&self, text: &str) -> bool {
        self.bank.contains_key(text) || self.words.contains_key(text)
    }

    fn penalize_skipped(&mut self, input: &str, text: &str) -> SkippedDelta {
        if input.is_empty() || text.is_empty() || !self.has_user_word(text) {
            return SkippedDelta::default();
        }
        let mut delta = SkippedDelta::default();
        if let Some(texts) = self.choices.get_mut(input) {
            if let Some(count) = texts.get_mut(text) {
                let prev = *count;
                let next = prev / 2;
                delta.choice_delta = prev - next;
                if next == 0 {
                    texts.remove(text);
                } else {
                    *count = next;
                }
                self.choices_dirty = true;
            }
            if texts.is_empty() {
                self.choices.remove(input);
            }
        }
        let full_pinyin = self.bank.get(text).is_some_and(|word| {
            word.language == WordLanguage::Chinese
                && word.pinyin.split_whitespace().collect::<String>() == input
        });
        if full_pinyin && let Some(count) = self.counts.get_mut(&*count_key(text)) {
            let prev = *count;
            let next = prev / 2;
            delta.count_delta = prev - next;
            if next == 0 {
                self.counts.remove(&*count_key(text));
            } else {
                *count = next;
            }
            self.dirty = true;
        }
        tracing::debug!(input, text, ?delta, "跳过首位用户词，隐式降权");
        delta
    }

    fn restore_skipped(&mut self, input: &str, text: &str, delta: SkippedDelta) {
        if input.is_empty() || text.is_empty() || delta.is_empty() {
            return;
        }
        if delta.choice_delta > 0 {
            let entry = self
                .choices
                .entry(input.to_owned())
                .or_default()
                .entry(text.to_owned())
                .or_insert(0);
            *entry = entry.saturating_add(delta.choice_delta);
            self.choices_dirty = true;
        }
        if delta.count_delta > 0 {
            let entry = self.counts.entry(count_key(text).into_owned()).or_insert(0);
            *entry = entry.saturating_add(delta.count_delta);
            self.dirty = true;
        }
        tracing::debug!(input, text, ?delta, "退格撤回，恢复跳过降权");
    }

    fn learn_english_word(&mut self, text: &str, weight: f64) {
        if text.is_empty() {
            return;
        }
        if !self.bank.contains_key(text) {
            self.bank.insert(
                text.to_owned(),
                BankWord::new(WordLanguage::English, String::new(), weight),
            );
        }
        self.bank_dirty = true;
        self.rebuild_bank();
        tracing::debug!(text, weight, "记录自造英文词");
    }

    fn set_user_word_weight(&mut self, text: &str, weight: f64) -> bool {
        let Some(word) = self.bank.get_mut(text) else {
            return false;
        };
        word.set_weight(weight);
        self.bank_dirty = true;
        self.rebuild_bank();
        tracing::debug!(text, weight, "设置页改自造词权重");
        true
    }

    fn remove_user_word(&mut self, text: &str) -> bool {
        if self.bank.remove(text).is_none() {
            return false;
        }
        self.bank_dirty = true;
        self.rebuild_bank();
        tracing::debug!(text, "设置页删除自造词");
        true
    }

    fn user_words(&self) -> Option<&Dictionary> {
        self.user_dictionary.as_ref()
    }

    fn learn_shape_word(&mut self, code: &str, text: &str, weight: f64) {
        if code.is_empty() || text.is_empty() {
            return;
        }
        let weight = weight.max(1.0).min(f64::from(u32::MAX)) as u32;
        self.shape_words.learn(code, text, weight);
        self.shape_dirty = true;
        tracing::debug!(code, text, weight, "记录形码用户词");
    }

    fn shape_words(&self) -> Option<&ShapeWordList> {
        (!self.shape_words.is_empty()).then_some(&self.shape_words)
    }

    fn set_shape_words_path(&mut self, path: &std::path::Path) {
        if self.shape_path.as_deref() == Some(path) {
            return;
        }
        // 先把上一个方案还没落盘的学习结果写回去，再换文件读新方案的。
        if self.shape_dirty {
            let old = self
                .shape_path
                .clone()
                .or_else(|| self.path.as_deref().map(Self::shape_words_path));
            if let Some(old) = old {
                let _ = self.save_shape_words_to(&old);
            }
        }
        self.shape_path = Some(path.to_path_buf());
        self.shape_words = ShapeWordList::default();
        match read_text_lossy(path) {
            Ok(Some(source)) => {
                let (list, problems) = ShapeWordList::parse(&source);
                self.shape_words = list;
                note_skipped(path, problems.len());
            }
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "新方案的形码用户词读不出来，本次从空表开始");
            }
        }
        tracing::info!(path = %path.display(), entries = self.shape_words.len(), "形码用户词已切到当前方案");
    }

    fn is_user_word(&self, text: &str) -> bool {
        if self.words.contains_key(text) || self.english.contains_key(&text.to_ascii_lowercase()) {
            return true;
        }
        // 自造词：中文按原样，英文大小写不敏感（反引号把英文候选变成大写后角标也要在）
        self.bank.iter().any(|(key, word)| {
            key == text
                || (word.language == WordLanguage::English && key.eq_ignore_ascii_case(text))
        })
    }

    fn learn_english(&mut self, word: &str) {
        if word.is_empty() {
            return;
        }
        let entry = self
            .english
            .entry(word.to_ascii_lowercase())
            .or_insert_with(|| (word.to_owned(), 0));
        entry.1 += 1;
        let count = entry.1;
        self.english_dirty = true;
        self.rebuild_english();
        tracing::debug!(word, count, "记录个人英文词");
    }

    fn user_english(&self) -> Option<&WordList> {
        self.english_list.as_ref()
    }

    fn record_transition(&mut self, context: Context<'_>, word: &str, times: u32) {
        if word.is_empty() || times == 0 {
            return;
        }
        self.ngram.record_times(context, word, times);
        self.ngram_dirty = true;
        tracing::debug!(?context, word, times, "记录词转移");
    }

    fn user_ngram(&self) -> Option<&UserNgram> {
        (!self.ngram.is_empty()).then_some(&self.ngram)
    }

    fn record_typo(&mut self, typed: &str, intended: &str) {
        if typed.is_empty() || intended.is_empty() {
            return;
        }
        *self
            .typos
            .entry(typed.to_owned())
            .or_default()
            .entry(intended.to_owned())
            .or_default() += 1;
        self.typos_dirty = true;
        tracing::debug!(typed, intended, "记录敲错");
    }

    fn unrecord_typo(&mut self, typed: &str, intended: &str) {
        let Some(intended_counts) = self.typos.get_mut(typed) else {
            return;
        };
        if let Some(count) = intended_counts.get_mut(intended) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                intended_counts.remove(intended);
            }
            self.typos_dirty = true;
        }
        if intended_counts.is_empty() {
            self.typos.remove(typed);
        }
    }

    fn typo_count(&self, typed: &str, intended: &str) -> u32 {
        self.typos
            .get(typed)
            .and_then(|intended_counts| intended_counts.get(intended))
            .copied()
            .unwrap_or(0)
    }

    fn forget(&mut self, text: &str) -> Forgotten {
        let mut forgotten = Forgotten::default();
        let removed_words = self.words.remove(text).is_some();
        let removed_bank = self.bank.remove(text).is_some();
        if removed_words || removed_bank {
            forgotten.user_word = true;
            self.words_dirty |= removed_words;
            self.bank_dirty |= removed_bank;
            self.rebuild_bank();
        }
        if self.shape_words.remove(text) {
            forgotten.user_word = true;
            self.shape_dirty = true;
        }
        if self.counts.remove(&*count_key(text)).is_some() {
            forgotten.learning = true;
            self.dirty = true;
        }
        let mut emptied = Vec::new();
        for (input, texts) in &mut self.choices {
            if texts.remove(text).is_some() {
                forgotten.learning = true;
                self.choices_dirty = true;
                if texts.is_empty() {
                    emptied.push(input.clone());
                }
            }
        }
        for input in emptied {
            self.choices.remove(&input);
        }
        if self.ngram.forget_word(text) > 0 {
            forgotten.learning = true;
            self.ngram_dirty = true;
        }
        tracing::debug!(text, ?forgotten, "删除词");
        forgotten
    }

    fn forget_english(&mut self, word: &str) -> bool {
        if self.english.remove(&word.to_ascii_lowercase()).is_none() {
            return false;
        }
        self.english_dirty = true;
        self.rebuild_english();
        true
    }

    fn reset_learning(&mut self) {
        self.counts.clear();
        self.words.clear();
        self.bank.clear();
        self.ngram = UserNgram::default();
        self.choices.clear();
        self.english.clear();
        self.typos.clear();
        self.shape_words = ShapeWordList::default();
        self.rebuild_bank();
        self.dirty = true;
        self.words_dirty = true;
        self.bank_dirty = true;
        self.ngram_dirty = true;
        self.choices_dirty = true;
        self.english_dirty = true;
        self.typos_dirty = true;
        self.shape_dirty = true;
        tracing::info!("用户学习数据已清空");
    }

    fn flush(&mut self) {
        let Some(path) = self.path.clone() else {
            return;
        };
        if self.dirty {
            match self.save_to(&path) {
                Ok(()) => {
                    tracing::info!(path = %path.display(), entries = self.counts.len(), "用户词频已保存")
                }
                Err(error) => tracing::warn!(path = %path.display(), %error, "用户词频保存失败"),
            }
        }
        if self.words_dirty {
            let words_path = Self::words_path(&path);
            match self.save_words_to(&words_path) {
                Ok(()) => {
                    tracing::info!(path = %words_path.display(), entries = self.words.len(), "用户词已保存")
                }
                Err(error) => {
                    tracing::warn!(path = %words_path.display(), %error, "用户词保存失败")
                }
            }
        }
        if self.shape_dirty {
            let shape_path = self
                .shape_path
                .clone()
                .unwrap_or_else(|| Self::shape_words_path(&path));
            match self.save_shape_words_to(&shape_path) {
                Ok(()) => {
                    tracing::info!(path = %shape_path.display(), entries = self.shape_words.len(), "形码用户词已保存")
                }
                Err(error) => {
                    tracing::warn!(path = %shape_path.display(), %error, "形码用户词保存失败")
                }
            }
        }
        if self.bank_dirty
            && let Some(bank_path) = self.bank_path.clone()
        {
            match self.save_bank_to(&bank_path) {
                Ok(()) => {
                    tracing::info!(path = %bank_path.display(), entries = self.bank.len(), "自造词库已保存")
                }
                Err(error) => {
                    tracing::warn!(path = %bank_path.display(), %error, "自造词库保存失败")
                }
            }
        }
        if self.english_dirty {
            let english_path = Self::english_path(&path);
            match self.save_english_to(&english_path) {
                Ok(()) => {
                    tracing::info!(path = %english_path.display(), entries = self.english.len(), "个人英文词已保存")
                }
                Err(error) => {
                    tracing::warn!(path = %english_path.display(), %error, "个人英文词保存失败")
                }
            }
        }
        if self.ngram_dirty {
            let ngram_path = Self::ngram_path(&path);
            match self.save_ngram_to(&ngram_path) {
                Ok(()) => {
                    tracing::info!(path = %ngram_path.display(), transitions = self.ngram.transition_count(), "个人 n-gram 已保存")
                }
                Err(error) => {
                    tracing::warn!(path = %ngram_path.display(), %error, "个人 n-gram 保存失败")
                }
            }
        }
        if self.choices_dirty {
            let choices_path = Self::choices_path(&path);
            match self.save_choices_to(&choices_path) {
                Ok(()) => {
                    tracing::info!(path = %choices_path.display(), entries = self.choice_count(), "输入串选择已保存")
                }
                Err(error) => {
                    tracing::warn!(path = %choices_path.display(), %error, "输入串选择保存失败")
                }
            }
        }
        if self.typos_dirty {
            let typos_path = Self::typos_path(&path);
            match self.save_typos_to(&typos_path) {
                Ok(()) => {
                    tracing::info!(path = %typos_path.display(), entries = self.typo_count_total(), "个人敲错表已保存")
                }
                Err(error) => {
                    tracing::warn!(path = %typos_path.display(), %error, "个人敲错表保存失败")
                }
            }
        }
    }
}
