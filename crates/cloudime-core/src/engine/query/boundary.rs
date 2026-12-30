//! 全拼完整输入的跨音节换位备选。
//!
//! `limaina` 里的 `mian` 敲成 `main`，末键又和后一个元音拼成合法音节（`mai'na`）时，每个音节都合法、
//! 普通纠错不会触发；这里只对弱词相邻的边界尝试末三键换位，给出修过的整句备选。

use super::*;
use crate::correction::{self, typo};
use crate::sentence::{Conversion, SentenceWord};

/// 扣过换位代价后，还须领先原样路径的分差（nat）。
const BOUNDARY_TRANSPOSE_MARGIN: f64 = 2.0;

impl Engine {
    /// 原样整句是多个词、且相邻弱词边界可以把末三键换位修成另一个完整音节时，返回修过的整句候选。
    pub(super) fn boundary_transpose_candidate(
        &self,
        scope: &str,
        patterns: &[cloudime_dictionary::SyllablePattern<'_>],
        raw: &Conversion,
    ) -> Option<Candidate> {
        if self.shuangpin.is_some()
            || raw.word_count() <= 1
            || raw.altered()
            || raw.has_placeholder()
            || !correction::eligible(scope)
            || !patterns.iter().all(|pattern| pattern.complete)
            || self.learner.raw_count(scope) != 0
        {
            return None;
        }

        let mut weak = raw.words.iter().flat_map(|word| {
            std::iter::repeat_n(self.is_weak_sentence_word(word), word.syllables.len())
        });
        let mut previous_weak = weak.next()?;
        let mut best: Option<(Conversion, f64)> = None;
        let mut best_score = raw.score + BOUNDARY_TRANSPOSE_MARGIN;
        for (index, (pair, next_weak)) in patterns.windows(2).zip(weak).enumerate() {
            let at_weak_boundary = previous_weak || next_weak;
            previous_weak = next_weak;
            if !at_weak_boundary {
                continue;
            }
            let (left, right) = (pair[0].text, pair[1].text);
            let Some((right_first, right_rest)) = right.split_at_checked(1) else {
                continue;
            };
            if !parser::is_syllable(right_rest) {
                continue;
            }
            let typed = [left, right_first].concat();
            for swap in typed.len().saturating_sub(3)..typed.len().saturating_sub(1) {
                let mut repaired = typed.as_bytes().to_vec();
                repaired.swap(swap, swap + 1);
                let Ok(repaired) = str::from_utf8(&repaired) else {
                    continue;
                };
                if !typo::is_boundary_transpose(&typed, repaired) {
                    continue;
                }
                let mut corrected = patterns.to_vec();
                corrected[index] = cloudime_dictionary::SyllablePattern::complete(repaired);
                corrected[index + 1] = cloudime_dictionary::SyllablePattern::complete(right_rest);
                let Some(path) = self.convert_sentence_cached(&corrected) else {
                    continue;
                };
                let accepted = self.learner.typo_count(&typed, repaired);
                let score = path.score - self.typo_costs.correction_cost(true, accepted);
                if score > best_score
                    && !path.altered()
                    && !path.has_placeholder()
                    && word_covers_repair(&path, index)
                {
                    best_score = score;
                    best = Some((path, score));
                }
            }
        }
        let (path, _) = best?;
        Some(Candidate {
            kind: if path.word_count() >= 2 {
                CandidateKind::Sentence
            } else {
                CandidateKind::Chinese
            },
            text: path.text,
            display: None,
            syllables: path.syllables,
            reading: None,
            auxiliary: None,
            auxiliary_typed: None,
            syllable_correction: None,
        })
    }

    fn is_weak_sentence_word(&self, word: &SentenceWord) -> bool {
        word.text.chars().count() == 1 || self.language_model.log_prob(None, &word.text).is_none()
    }
}

/// 修过的音节要落在词里，免得换位只拿另一个高频单字投机。
fn word_covers_repair(path: &Conversion, index: usize) -> bool {
    path.words
        .iter()
        .flat_map(|word| std::iter::repeat_n(word, word.syllables.len()))
        .nth(index)
        .is_some_and(|word| word.syllables.len() >= 2)
}
