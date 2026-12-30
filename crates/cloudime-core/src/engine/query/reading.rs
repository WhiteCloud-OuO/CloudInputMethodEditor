//! 双拼读法分层与静态词库评分。
//!
//! 完整双拼读法（每个音节都完整，或只有末尾那半个没打完的前缀）保持原顺序排在最前，
//! 纯完整双拼输入不经过下面的简拼评分；含简拼 / 混合读法按词库 Viterbi 的每音节平均分排序，
//! 再叠一个很弱的简拼代价，避免同分时让全简拼凭单字高频压过有词库证据的混合读法。

use std::collections::HashSet;

use cloudime_dictionary::SyllablePattern;

use crate::candidate::{Candidate, CandidateKind};
use crate::engine::{
    ALTERNATE_MIN_SYLLABLES, CHOICE_SENTENCE_CANDIDATES, Engine, RESCORE_PATHS, SENTENCE_CANDIDATES,
};
use crate::parser::Segmentation;
use crate::sentence::{self, Conversion};

use super::{
    PoolRank, push_sentence, sentence_display_limit, sentence_structure, sentence_weight_boost,
};

/// 每个简拼音节在静态词库平均分上再扣的弱代价（nat），只用于同档读法间的取舍。
const READING_ABBREVIATION_PENALTY: f64 = 0.35;

/// 残码读法（没用完按键）每少覆盖一个键再扣的分；有覆盖全的读法时直接不保留它。
const READING_UNCOVERED_PENALTY: f64 = 4.0;

/// 双拼整句最多试几种结构不同的读法；超过这个数就回到「只打分不组句」。
const SENTENCE_READING_LIMIT: usize = 3;

/// 双拼词级查词最多给排在前面的几种读法；其余低分读法只参与静态评分，不逐种查词 / 排候选。
pub(super) const CANDIDATE_READING_LIMIT: usize = 4;

/// 简拼 / 混合读法先按单音节词库分粗排，只给前几种候选读法跑完整词图 Viterbi；
/// 其余读法按粗排分排在后面，避免每次按键给几十种读法逐个查跨度。
const FULL_SCORE_READING_LIMIT: usize = 8;

/// 多读法并行组句时，每个读法最多生成几条整句路径（接选词模型且输入够长时）。
const MULTI_READING_CHOICE_PATHS: usize = 6;

/// 一条整句候选（来源读法在合并阶段用来排序 / 去重，到这里只剩候选与权重）。
struct TaggedSentence {
    candidate: Candidate,
    weight: f64,
}

/// 完整双拼读法：除末尾未打完的前缀外，每个音节都完整；末尾的单键简拼 / 零声母组不算。
pub(super) fn is_complete_reading(segmentation: &Segmentation) -> bool {
    let count = segmentation.syllables.len();
    segmentation
        .syllables
        .iter()
        .enumerate()
        .all(|(index, syllable)| {
            syllable.complete
                || (index + 1 == count && !syllable.initial && syllable.group.is_empty())
        })
}

/// 读法里的简拼音节数（末尾那半个也算，完整读法只在 A 层，不参与扣分）。
fn abbreviated_syllables(segmentation: &Segmentation) -> usize {
    segmentation
        .syllables
        .iter()
        .filter(|syllable| !syllable.complete)
        .count()
}

impl Engine {
    /// 给双拼的候选读法排序：完整双拼读法保持原顺序在前；其余读法按静态词库 Viterbi
    /// 的每音节平均分降序（同分保持原顺序）。`spans` 与 `segmentations` 一一对应，一起重排。
    pub(super) fn rank_reading_segmentations(
        &self,
        segmentations: &mut Vec<Segmentation>,
        spans: &mut Vec<Vec<usize>>,
        key_count: usize,
    ) {
        if segmentations.is_empty() || segmentations.len() != spans.len() {
            return;
        }
        let coverage = |spans: &[Vec<usize>]| -> Vec<usize> {
            spans
                .iter()
                .map(|span| span.last().copied().unwrap_or(0))
                .collect()
        };
        // 有读法覆盖全部按键时，丢掉尾巴上没解出来的残码读法（它只读了前半截，
        // 却可能因为全是完整音节被误当成完整双拼）；只剩残码时保留它当普通前缀候选。
        let covered = coverage(spans);
        if covered.iter().any(|length| *length >= key_count)
            && covered.iter().any(|length| *length < key_count)
        {
            let old_segmentations = std::mem::take(segmentations);
            let old_spans = std::mem::take(spans);
            for ((segmentation, span), length) in
                old_segmentations.into_iter().zip(old_spans).zip(covered)
            {
                if length >= key_count {
                    segmentations.push(segmentation);
                    spans.push(span);
                }
            }
        }
        if segmentations.len() <= 1 {
            return;
        }
        let covered = coverage(spans);
        // 有能直接出整句的完整双拼读法时，完整层之后的简拼读法不会成为代表 / 整句 / 选词输入，
        // 不必为它们跑词库评分：纯完整双拼输入延迟与行为都保持原样。
        let complete_wins = segmentations
            .iter()
            .enumerate()
            .any(|(index, segmentation)| {
                is_complete_reading(segmentation)
                    && segmentation.syllables.len() >= 2
                    && covered[index] >= key_count
            });
        let uncovered_penalty = |index: usize| {
            READING_UNCOVERED_PENALTY * key_count.saturating_sub(covered[index]) as f64
        };
        let mut ranked = Vec::with_capacity(segmentations.len());
        let mut abbreviated = Vec::new();
        for (index, segmentation) in segmentations.iter().enumerate() {
            let covers_all = covered[index] >= key_count;
            let complete = is_complete_reading(segmentation) && covers_all;
            let full_last = segmentation
                .syllables
                .last()
                .is_some_and(|syllable| syllable.complete);
            if complete || complete_wins {
                ranked.push((index, complete, full_last, 0.0, false, 0.0));
            } else {
                abbreviated.push(index);
            }
        }
        if abbreviated.len() <= FULL_SCORE_READING_LIMIT {
            for index in abbreviated {
                let score =
                    self.reading_static_score(&segmentations[index]) - uncovered_penalty(index);
                let full_last = segmentations[index]
                    .syllables
                    .last()
                    .is_some_and(|syllable| syllable.complete);
                ranked.push((index, false, full_last, score, true, 0.0));
            }
        } else {
            let mut pre_scores: Vec<(usize, f64)> = abbreviated
                .into_iter()
                .map(|index| {
                    (
                        index,
                        self.reading_unigram_score(&segmentations[index])
                            - uncovered_penalty(index),
                    )
                })
                .collect();
            pre_scores.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            let shortlist: HashSet<usize> = pre_scores
                .iter()
                .take(FULL_SCORE_READING_LIMIT)
                .map(|(index, _)| *index)
                .collect();
            for (index, pre_score) in pre_scores {
                let full_scored = shortlist.contains(&index);
                let score = if full_scored {
                    self.reading_static_score(&segmentations[index]) - uncovered_penalty(index)
                } else {
                    pre_score
                };
                let full_last = segmentations[index]
                    .syllables
                    .last()
                    .is_some_and(|syllable| syllable.complete);
                ranked.push((index, false, full_last, score, full_scored, pre_score));
            }
        }
        ranked.sort_by(|a, b| {
            (!a.1).cmp(&!b.1).then_with(|| {
                if a.1 {
                    (!a.2).cmp(&!b.2).then_with(|| a.0.cmp(&b.0))
                } else {
                    b.4.cmp(&a.4)
                        .then_with(|| {
                            if a.4 {
                                b.3.total_cmp(&a.3)
                            } else {
                                b.5.total_cmp(&a.5)
                            }
                        })
                        .then_with(|| a.0.cmp(&b.0))
                }
            })
        });
        let order: Vec<usize> = ranked.into_iter().map(|(index, ..)| index).collect();
        let old_segmentations = segmentations.clone();
        let old_spans = spans.clone();
        *segmentations = order
            .iter()
            .map(|&index| old_segmentations[index].clone())
            .collect();
        *spans = order
            .iter()
            .map(|&index| old_spans[index].clone())
            .collect();
    }

    /// 双拼整句用的代表读法：有可出整句的完整双拼读法时只用它（纯完整双拼隔离）；
    /// 否则在已按静态词库排好序的简拼 / 混合读法里取最多三种结构不同的读法。
    pub(super) fn selected_sentence_readings<'a>(
        &self,
        segmentations: &'a [Segmentation],
    ) -> Vec<&'a Segmentation> {
        if let Some(complete) = segmentations.iter().find(|segmentation| {
            is_complete_reading(segmentation) && segmentation.syllables.len() >= 2
        }) {
            return vec![complete];
        }
        distinct_sentence_readings(segmentations.iter(), SENTENCE_READING_LIMIT)
    }

    /// 完整双拼读法组不出整句时的兜底：给简拼 / 混合读法补上静态词库评分，取前三。
    pub(super) fn fallback_sentence_readings<'a>(
        &self,
        segmentations: &'a [Segmentation],
    ) -> Vec<&'a Segmentation> {
        let mut scored: Vec<(usize, f64, &'a Segmentation)> = segmentations
            .iter()
            .enumerate()
            .filter(|(_, segmentation)| {
                !is_complete_reading(segmentation) && segmentation.syllables.len() >= 2
            })
            .map(|(index, segmentation)| {
                (index, self.reading_static_score(segmentation), segmentation)
            })
            .collect();
        scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        distinct_sentence_readings(
            scored.into_iter().map(|(_, _, segmentation)| segmentation),
            SENTENCE_READING_LIMIT,
        )
    }

    /// 双拼整句候选进池：按静态分保留最多三种代表读法，分别生成整句；去重、截断后
    /// 把所有路径交神经整句重打分一次，候选来源读法只用于去重 / 顺序，最终结构键沿用首要读法。
    pub(super) fn push_shuangpin_sentences(
        &self,
        pool: &mut Vec<(Candidate, PoolRank)>,
        segmentations: &[Segmentation],
    ) {
        let selected = self.selected_sentence_readings(segmentations);
        if selected.is_empty() {
            return;
        }
        let mut primary = selected[0];
        let sentences = if selected.len() == 1 {
            let single = self.single_reading_sentences(pool, primary);
            let spelled_exactly = !single.is_empty() || {
                let letters = primary.joined("");
                pool.iter().any(|(candidate, _)| {
                    candidate.kind == CandidateKind::Chinese
                        && cloudime_dictionary::syllables_match(&letters, &candidate.syllables)
                })
            };
            if spelled_exactly || !is_complete_reading(primary) {
                single
            } else {
                // 完整双拼读法在词库里组不出整句、也没有整段命中的词时才回退到简拼 / 混合读法，
                // 不让纯完整双拼为简拼读法额外支付评分 / 组句延迟。
                let fallback = self.fallback_sentence_readings(segmentations);
                if fallback.is_empty() {
                    single
                } else {
                    primary = fallback[0];
                    if fallback.len() == 1 {
                        self.single_reading_sentences(pool, primary)
                    } else {
                        self.combined_reading_sentences(pool, &fallback)
                    }
                }
            }
        } else {
            self.combined_reading_sentences(pool, &selected)
        };
        if sentences.is_empty() {
            return;
        }
        let scope = self.composition.scope();
        let keys = if self.shape_z_mode() {
            scope.strip_prefix('z').unwrap_or(scope)
        } else {
            scope
        };
        let full = keys.chars().filter(|character| *character != '\'').count();
        let (abbreviated, full_last) = sentence_structure(primary);
        let sentence_rank = |order: usize, text: &str, weight: f64| -> PoolRank {
            (
                full,
                abbreviated,
                full_last,
                true,
                0,
                weight * sentence_weight_boost(text),
                order + 2,
            )
        };
        let mut seen = HashSet::new();
        let mut order = 0;
        for sentence in sentences {
            if !seen.insert(sentence.candidate.text.clone()) {
                continue;
            }
            let rank = sentence_rank(order, &sentence.candidate.text, sentence.weight);
            push_sentence(pool, sentence.candidate, rank);
            order += 1;
        }
    }

    fn single_reading_sentences(
        &self,
        pool: &[(Candidate, PoolRank)],
        reading: &Segmentation,
    ) -> Vec<TaggedSentence> {
        self.plain_sentence(pool, reading)
            .into_iter()
            .map(|(candidate, weight)| TaggedSentence { candidate, weight })
            .collect()
    }

    fn combined_reading_sentences(
        &self,
        pool: &[(Candidate, PoolRank)],
        readings: &[&Segmentation],
    ) -> Vec<TaggedSentence> {
        let long = readings
            .iter()
            .any(|reading| reading.syllables.len() >= ALTERNATE_MIN_SYLLABLES);
        let choice = self.has_choice_model() && long;
        let per_reading = if choice {
            MULTI_READING_CHOICE_PATHS
        } else if long {
            SENTENCE_CANDIDATES
        } else {
            1
        };
        let scorer_applies = self.sentence_scorer_applies_patterns(&readings[0].patterns());
        let syllables = readings
            .first()
            .map_or(0, |reading| reading.syllables.len());
        let cap = if choice {
            CHOICE_SENTENCE_CANDIDATES
        } else if scorer_applies {
            RESCORE_PATHS
        } else {
            sentence_display_limit(syllables) * SENTENCE_READING_LIMIT
        };
        // (来源读法下标, 该读法内路径名次, 路径)
        let mut paths: Vec<(usize, usize, Conversion)> = Vec::new();
        for (reading_index, reading) in readings.iter().enumerate() {
            if reading.syllables.len() < 2 {
                continue;
            }
            let conversions = self.sentence_paths_with_rescore(
                &reading.patterns(),
                false,
                per_reading,
                None,
                false,
                true,
            );
            let Some(first) = conversions.first() else {
                continue;
            };
            if first.altered() {
                let letters = reading.joined("");
                let spelled_exactly = pool.iter().any(|(candidate, _)| {
                    candidate.kind == CandidateKind::Chinese
                        && cloudime_dictionary::syllables_match(&letters, &candidate.syllables)
                });
                if spelled_exactly {
                    continue;
                }
            }
            if first.has_placeholder() {
                continue;
            }
            if first.word_count() < 2
                && !(first.altered() && first.syllables.len() == reading.syllables.len())
            {
                continue;
            }
            let mut added = 0;
            for (order, conversion) in conversions.into_iter().enumerate() {
                if added >= per_reading {
                    break;
                }
                if conversion.has_placeholder() {
                    continue;
                }
                let valid = conversion.word_count() >= 2
                    || (order == 0
                        && conversion.altered()
                        && conversion.syllables.len() == reading.syllables.len());
                if !valid {
                    continue;
                }
                paths.push((reading_index, order, conversion));
                added += 1;
            }
        }
        if paths.is_empty() {
            return Vec::new();
        }
        // 静态分靠前的读法 / 路径先出现；同文本只留第一条。
        paths.sort_by_key(|(reading_index, order, _)| (*reading_index, *order));
        let mut seen = HashSet::new();
        paths.retain(|(_, _, conversion)| seen.insert(conversion.text.clone()));
        paths.truncate(cap);
        if scorer_applies && paths.len() > 1 {
            let mut conversions: Vec<Conversion> = paths
                .into_iter()
                .map(|(_, _, conversion)| conversion)
                .collect();
            self.rescore_paths(&mut conversions);
            return conversions
                .into_iter()
                .map(sentence_from_conversion)
                .collect();
        }
        paths
            .into_iter()
            .map(|(_, _, conversion)| sentence_from_conversion(conversion))
            .collect()
    }

    /// 单音节粗排分：每个音节取命中词库里最高频词的 log 概率再按音节数平均，
    /// 用来在完整词图 Viterbi 之前先筛掉明显不像话的简拼读法。单音节格子都走 `lex:` 缓存。
    fn reading_unigram_score(&self, segmentation: &Segmentation) -> f64 {
        let patterns = segmentation.patterns();
        if patterns.is_empty() {
            return f64::NEG_INFINITY;
        }
        let dictionaries = self.all_dictionaries();
        let mut cache = self.span_cache.borrow_mut();
        let total: f64 = patterns
            .iter()
            .map(|pattern| sentence::lexicon_syllable_score(&dictionaries, pattern, &mut cache))
            .sum();
        total / patterns.len() as f64
            - READING_ABBREVIATION_PENALTY * abbreviated_syllables(segmentation) as f64
    }

    fn reading_static_score(&self, segmentation: &Segmentation) -> f64 {
        let patterns = segmentation.patterns();
        let positions: Vec<Vec<SyllablePattern<'_>>> =
            patterns.iter().map(|pattern| vec![*pattern]).collect();
        let dictionaries = self.all_dictionaries();
        let mut cache = self.span_cache.borrow_mut();
        let Some(total) = sentence::lexicon_viterbi_score(&dictionaries, &positions, &mut cache)
        else {
            return f64::NEG_INFINITY;
        };
        let syllables = segmentation.syllables.len().max(1) as f64;
        total / syllables
            - READING_ABBREVIATION_PENALTY * abbreviated_syllables(segmentation) as f64
    }
}

/// 挑出结构不同（音节完整性序列不同）的读法，保持调用方给的顺序。
fn distinct_sentence_readings<'a>(
    readings: impl Iterator<Item = &'a Segmentation>,
    limit: usize,
) -> Vec<&'a Segmentation> {
    let mut selected = Vec::new();
    let mut shapes = Vec::new();
    for reading in readings {
        if reading.syllables.len() < 2 {
            continue;
        }
        let shape = reading_shape(reading);
        if shapes.contains(&shape) {
            continue;
        }
        shapes.push(shape);
        selected.push(reading);
        if selected.len() >= limit {
            break;
        }
    }
    selected
}

/// 读法的结构形状：每个音节是完整（0）、末尾前缀（1）、声母简拼（2）还是零声母组（3）。
fn reading_shape(segmentation: &Segmentation) -> Vec<u8> {
    segmentation
        .syllables
        .iter()
        .map(|syllable| {
            if syllable.complete {
                0
            } else if syllable.initial {
                2
            } else if !syllable.group.is_empty() {
                3
            } else {
                1
            }
        })
        .collect()
}

fn sentence_from_conversion(conversion: Conversion) -> TaggedSentence {
    let weight = conversion.weight();
    let kind = if conversion.word_count() >= 2 {
        CandidateKind::Sentence
    } else {
        CandidateKind::Chinese
    };
    TaggedSentence {
        candidate: Candidate {
            text: conversion.text,
            display: None,
            kind,
            syllables: conversion.syllables,
            reading: None,
            auxiliary: None,
            auxiliary_typed: None,
            syllable_correction: None,
        },
        weight,
    }
}

#[cfg(test)]
mod tests {
    use super::super::sentence_structure;
    use super::*;
    use crate::engine::Engine;
    use crate::parser::Syllable;
    use cloudime_dictionary::Dictionary;

    fn segmentations(entries: Vec<Vec<Syllable>>) -> Vec<Segmentation> {
        entries
            .into_iter()
            .map(|syllables| Segmentation { syllables })
            .collect()
    }

    #[test]
    fn complete_readings_keep_their_original_order_and_tier() {
        let dictionary = Dictionary::parse("你好\tni hao\t9000\n").unwrap();
        let engine = Engine::new(dictionary);
        let full_unmatched = Segmentation {
            syllables: vec![Syllable::complete("xian")],
        };
        let full_matched = Segmentation {
            syllables: vec![Syllable::complete("ni"), Syllable::complete("hao")],
        };
        let abbreviated = Segmentation {
            syllables: vec![Syllable::initial("n"), Syllable::complete("hao")],
        };
        let mut readings = vec![
            full_unmatched.clone(),
            full_matched.clone(),
            abbreviated.clone(),
        ];
        let mut spans = vec![vec![0, 4], vec![0, 2, 4], vec![0, 1, 3]];
        engine.rank_reading_segmentations(&mut readings, &mut spans, 3);
        assert_eq!(
            readings,
            vec![full_unmatched, full_matched, abbreviated],
            "完整读法保持原顺序在前，简拼即使词库证据更强也不能越过"
        );
        assert!(is_complete_reading(&Segmentation {
            syllables: vec![Syllable::complete("ni"), Syllable::partial("h")],
        }));
        assert!(!is_complete_reading(&Segmentation {
            syllables: vec![Syllable::complete("ni"), Syllable::initial("h")],
        }));
        assert_eq!(
            abbreviated_syllables(&Segmentation {
                syllables: vec![Syllable::initial("n"), Syllable::initial("h")],
            }),
            2
        );
    }

    #[test]
    fn abbreviated_readings_are_ranked_by_lexicon_viterbi() {
        let dictionary = Dictionary::parse(
            "今天\tjin tian\t9000\n\
             天气\ttian qi\t9000\n\
             很好\then hao\t9000\n\
             今\tjin\t100\n\
             天\ttian\t100\n\
             气\tqi\t100\n\
             很\then\t100\n\
             航\thang\t10\n\
             才\tcai\t10\n",
        )
        .unwrap();
        let engine = Engine::new(dictionary);
        let target = Segmentation {
            syllables: vec![
                Syllable::initial("j"),
                Syllable::initial("t"),
                Syllable::initial("t"),
                Syllable::initial("q"),
                Syllable::initial("h"),
                Syllable::complete("hao"),
            ],
        };
        let structural = Segmentation {
            syllables: vec![
                Syllable::initial("j"),
                Syllable::initial("t"),
                Syllable::initial("t"),
                Syllable::initial("q"),
                Syllable::complete("hang"),
                Syllable::initial("c"),
            ],
        };
        // 旧的“非末尾简拼少者优先”会选 structural，词库证据则明显指向 target。
        assert_eq!(sentence_structure(&target), (5, true));
        assert_eq!(sentence_structure(&structural), (4, false));
        let mut readings =
            segmentations(vec![structural.syllables.clone(), target.syllables.clone()]);
        let target_span = vec![0, 1, 2, 3, 4, 5, 7];
        let mut spans = vec![vec![0, 1, 2, 3, 4, 6, 7], target_span.clone()];
        engine.rank_reading_segmentations(&mut readings, &mut spans, 7);
        assert_eq!(readings, vec![target, structural]);
        assert_eq!(spans, vec![target_span, vec![0, 1, 2, 3, 4, 6, 7]]);

        // 残码读法只覆盖前两个键，有覆盖全的读法时直接丢掉，不能凭“全完整音节”压过别人。
        let residual = Segmentation {
            syllables: vec![Syllable::complete("yun")],
        };
        let covered = Segmentation {
            syllables: vec![Syllable::initial("y"), Syllable::complete("pa")],
        };
        let mut readings = vec![residual, covered.clone()];
        let mut spans = vec![vec![0, 2], vec![0, 1, 3]];
        engine.rank_reading_segmentations(&mut readings, &mut spans, 3);
        assert_eq!(readings, vec![covered]);
        assert_eq!(spans, vec![vec![0, 1, 3]]);
    }

    #[test]
    fn sentence_readings_pick_three_distinct_shapes_and_isolate_complete_tier() {
        let engine = Engine::new(Dictionary::parse("你好\tni hao\t9000\n").unwrap());
        let complete = Segmentation {
            syllables: vec![Syllable::complete("ni"), Syllable::complete("hao")],
        };
        let mixed = Segmentation {
            syllables: vec![Syllable::initial("n"), Syllable::complete("hao")],
        };
        let readings = [complete.clone(), mixed.clone()];
        let selected = engine.selected_sentence_readings(&readings);
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0], &complete, "完整读法可出整句时简拼读法不参与");

        let a = Segmentation {
            syllables: vec![Syllable::initial("n"), Syllable::initial("h")],
        };
        let b = Segmentation {
            syllables: vec![Syllable::initial("n"), Syllable::complete("hao")],
        };
        let c = Segmentation {
            syllables: vec![Syllable::complete("nang"), Syllable::initial("h")],
        };
        let same_shape = Segmentation {
            syllables: vec![Syllable::initial("l"), Syllable::initial("t")],
        };
        let one_syllable = Segmentation {
            syllables: vec![Syllable::complete("nang")],
        };
        let readings = [one_syllable, a.clone(), b.clone(), same_shape, c.clone()];
        let selected = distinct_sentence_readings(readings.iter(), SENTENCE_READING_LIMIT);
        assert_eq!(selected, vec![&a, &b, &c]);
    }

    struct RecordingScorer(std::sync::Arc<std::sync::Mutex<Vec<Vec<String>>>>);

    impl crate::sentence::SentenceScorer for RecordingScorer {
        fn score(&self, _context: &str, texts: &[&str]) -> Vec<f64> {
            self.0
                .lock()
                .unwrap()
                .push(texts.iter().map(|text| (*text).to_owned()).collect());
            texts
                .iter()
                .map(|text| {
                    if *text == "今天天气航才" {
                        -1.0
                    } else {
                        -20.0
                    }
                })
                .collect()
        }
    }

    #[test]
    fn multiple_reading_sentences_are_combined_before_one_neural_rescore() {
        let dictionary = Dictionary::parse(
            "今天\tjin tian\t9000\n\
             天气\ttian qi\t9000\n\
             很好\then hao\t9000\n\
             航\thang\t8000\n\
             才\tcai\t8000\n",
        )
        .unwrap();
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let engine = Engine::new(dictionary).with_sentence_scorer(
            Box::new(RecordingScorer(calls.clone())),
            Some(1.0),
            None,
            None,
        );
        let target = Segmentation {
            syllables: vec![
                Syllable::initial("j"),
                Syllable::initial("t"),
                Syllable::initial("t"),
                Syllable::initial("q"),
                Syllable::initial("h"),
                Syllable::complete("hao"),
            ],
        };
        let alternate = Segmentation {
            syllables: vec![
                Syllable::initial("j"),
                Syllable::initial("t"),
                Syllable::initial("t"),
                Syllable::initial("q"),
                Syllable::complete("hang"),
                Syllable::initial("c"),
            ],
        };
        let sentences = engine.combined_reading_sentences(&[], &[&target, &alternate]);
        let calls = calls.lock().unwrap();
        assert_eq!(calls.len(), 1, "多个读法合并后只调用一次神经重打分");
        assert!(
            calls[0].len() <= RESCORE_PATHS,
            "交给神经模型的路径数有上限"
        );
        assert!(
            calls[0].iter().any(|text| text == "今天天气很好"),
            "{:?}",
            calls[0]
        );
        assert!(
            calls[0].iter().any(|text| text == "今天天气航才"),
            "{:?}",
            calls[0]
        );
        assert_eq!(
            sentences
                .first()
                .map(|sentence| sentence.candidate.text.as_str()),
            Some("今天天气航才"),
            "合并后按神经分重排"
        );
    }
}
