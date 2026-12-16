//! 静态词库 Viterbi：只按词库词频给一种读法打分，给双拼多读法排序用。
//!
//! 和整句转换共用格子候选缓存（[`SpanCache`]），但缓存键带独立前缀，不把语言模型 / 学习数据
//! 的候选混进来；查询也限量收词，只取每键最高频的几条，避免给 32 种读法逐个评分时把按键预算吃光。
//! 分数是路径上各词 log 概率之和，比较不同音节数的读法时由调用方按音节数归一。

use std::collections::HashSet;

use cloudime_dictionary::{Dictionary, Match, SyllablePattern};

use super::span::{SpanCache, SpanWord};
use super::{MAX_WORD_SYLLABLES, fallback_log_prob};

/// 静态读法评分在 [`SpanCache`] 里的键前缀，与整句转换的格子缓存区分开。
const LEXICON_CACHE_PREFIX: &str = "lex:";

/// 静态评分只看常用词长：更长词的词频证据弱，逐读法枚举格子的代价却很高。
const LEXICON_MAX_WORD_SYLLABLES: usize = 4;

/// 每个音节键只取词频最高的几条；静态评分只需知道这一格有没有像样的词。
const LEXICON_PER_KEY: usize = 2;

/// 一个格子最终留几个候选词。
const LEXICON_SPAN_CANDIDATES: usize = 8;

/// 词库里没有的孤立音节按这个 log 概率兜底，与整句转换同一口径。
const UNKNOWN_LOG_PROB: f64 = -30.0;

/// 单个音节位置（完整音节 / 声母 / 零声母组）的静态词库分：命中的最高频词词频取 log，
/// 没有命中用未知词兜底。结果复用 `lex:` 格子缓存，跨按键缓存声母 / 音节前缀统计。
pub fn lexicon_syllable_score(
    dictionaries: &[&Dictionary],
    pattern: &SyllablePattern<'_>,
    cache: &mut SpanCache,
) -> f64 {
    let total: f64 = dictionaries
        .iter()
        .map(|dictionary| dictionary.total_frequency() as f64)
        .sum::<f64>()
        .max(1.0);
    let log_total = total.ln();
    let span = [vec![*pattern]];
    let key = format!("{LEXICON_CACHE_PREFIX}{}", SpanCache::key(&span));
    let words = cache.get_or_insert_with(key, || span_words(dictionaries, &span));
    words
        .iter()
        .map(|word| fallback_log_prob(word.frequency, log_total))
        .fold(f64::NEG_INFINITY, f64::max)
        .max(UNKNOWN_LOG_PROB)
}

/// 词图上的静态词库得分：每个词贡献词频的一元 Viterbi，不接语言模型与个人数据。
pub fn lexicon_viterbi_score(
    dictionaries: &[&Dictionary],
    positions: &[Vec<SyllablePattern<'_>>],
    cache: &mut SpanCache,
) -> Option<f64> {
    let n = positions.len();
    if n == 0 {
        return None;
    }
    let total: f64 = dictionaries
        .iter()
        .map(|dictionary| dictionary.total_frequency() as f64)
        .sum::<f64>()
        .max(1.0);
    let log_total = total.ln();
    let mut best = vec![f64::NEG_INFINITY; n + 1];
    best[0] = 0.0;
    let max_span = MAX_WORD_SYLLABLES.min(LEXICON_MAX_WORD_SYLLABLES);
    for start in 0..n {
        if !best[start].is_finite() {
            continue;
        }
        for end in start + 1..=n.min(start + max_span) {
            let span = &positions[start..end];
            let key = format!("{LEXICON_CACHE_PREFIX}{}", SpanCache::key(span));
            let words = cache.get_or_insert_with(key, || span_words(dictionaries, span));
            if words.is_empty() {
                if end == start + 1 {
                    best[end] = best[end].max(best[start] + UNKNOWN_LOG_PROB);
                }
                continue;
            }
            for word in words.iter() {
                let score = best[start] + fallback_log_prob(word.frequency, log_total);
                if score > best[end] {
                    best[end] = score;
                }
            }
        }
    }
    best[n].is_finite().then_some(best[n])
}

/// 静态评分用的格子候选：按词库优先级去重，取词频最高的几条。
fn span_words(dictionaries: &[&Dictionary], span: &[Vec<SyllablePattern<'_>>]) -> Vec<SpanWord> {
    let mut hits: Vec<Match<'_>> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    for dictionary in dictionaries {
        let found = dictionary.lookup_exact_alt_limited(span, LEXICON_PER_KEY);
        let mut current: HashSet<&str> = HashSet::with_capacity(found.len());
        for hit in found {
            if seen.contains(hit.text) {
                continue;
            }
            current.insert(hit.text);
            hits.push(hit);
        }
        seen.extend(current);
    }
    let mut ranked: Vec<Match<'_>> = hits;
    ranked.sort_by_key(|hit| std::cmp::Reverse(hit.frequency));
    let mut texts = HashSet::new();
    ranked
        .into_iter()
        .filter(|hit| texts.insert(hit.text))
        .take(LEXICON_SPAN_CANDIDATES)
        .map(|hit| SpanWord {
            text: hit.text.to_owned(),
            syllables: hit.syllables().map(str::to_owned).collect(),
            frequency: hit.frequency,
            penalty: 0.0,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn syllable_scores_reuse_the_lexicon_cache() {
        let dictionary = Dictionary::parse("你\tni\t9000\n拿\tna\t100\n").unwrap();
        let dictionaries = [&dictionary];
        let mut cache = SpanCache::default();
        let pattern = SyllablePattern::initial("n");
        let first = lexicon_syllable_score(&dictionaries, &pattern, &mut cache);
        assert_eq!(cache.len(), 1);
        let second = lexicon_syllable_score(&dictionaries, &pattern, &mut cache);
        assert_eq!(first, second);
        assert_eq!(cache.len(), 1, "同一个声母前缀不重复查库");
        assert!(first.is_finite());
    }
}
