//! 选词模型（知意）：候选页重排与按音节出字。
//!
//! 规则照知意输入法的 laya 重排：只看前 18 条候选里盖住整段输入的，模型分 + 语言模型分 + 原位置先验；
//! 按音节出字则给整句词图提供每个音节的字分布。打分在后台线程做，按键回调不等模型。

mod char_table;
mod model;
mod ranker;
mod request;
mod tier;
mod worker;

use std::sync::Arc;

use crate::candidate::{Candidate, CandidateKind};
use crate::sentence::{self, LanguageModel};

use super::{ALTERNATE_MIN_SYLLABLES, Engine, Learner, SENTENCE_CANDIDATES, take_last_chars};

pub use char_table::CharTable;
pub use model::ChoiceModel;
pub use tier::ChoiceTier;

pub(super) use ranker::ChoiceRanker;
use request::{ChoiceRequest, ComposeRequest};
use worker::{Finished, Job};

#[cfg(test)]
mod tests;

/// 最多看前这么多条候选（知意 `laya` 的 2 × 每页 9 条），各档在这以内取；
/// 短语补窗时可能再多一条词候选。
const WINDOW: usize = 18;

/// 至少这么多条可比的才重排。
const MIN_CANDIDATES: usize = 2;

/// 二元语言模型分的权重（知意 `laya.ngram_weight`）。
const LM_WEIGHT: f64 = 1.0;

/// 中文位置先验的权重。
const RANK_WEIGHT: f64 = 1.0;

/// 整句候选的语言模型分与位置先验再乘这个数，避免同一个判断被数三遍。
const SENTENCE_TERMS_SCALE: f64 = 0.5;

/// 补进模型窗口的词候选：它的原位置被整句候选占满，位置先验和 LM 都不能照原排名算；
/// 几乎不参与，让模型分自己决定。
const FALLBACK_TERMS_SCALE: f64 = 0.1;

/// 短语输入（4–8 音节，约 4–8 个汉字）把最好的词候选补进模型窗口并保在前 3 条；
/// 两三个字的词本来就在窗口里，补进去反而会把正确的词挤掉；再长交给整句候选。
const FALLBACK_MIN_SYLLABLES: usize = 4;
const FALLBACK_MAX_SYLLABLES: usize = 8;

/// 这次输入是不是短语：只有这个长度段才做词候选补窗 / 保底。
fn fallback_length(syllables: usize) -> bool {
    (FALLBACK_MIN_SYLLABLES..=FALLBACK_MAX_SYLLABLES).contains(&syllables)
}

/// 英文位置先验的权重。
const ENGLISH_RANK_WEIGHT: f64 = 0.2;

/// 中文候选原来在第几位的 ln P：冻结输入日志的选中位置分布。
const CHINESE_RANK_LOG_PROB: [f64; WINDOW] = [
    -0.071, -3.443, -4.197, -4.944, -5.683, -6.077, -6.554, -6.611, -6.736, -6.736, -7.652, -7.498,
    -7.365, -7.835, -8.346, -7.835, -8.346, -8.346,
];

/// 英文候选同上。
const ENGLISH_RANK_LOG_PROB: [f64; 5] = [-0.171, -3.02, -3.02, -4.561, -5.659];

/// 整句词图里字分布得分的权重。
const EMISSION_WEIGHT: f64 = 0.5;

/// 字分布里一个字的最低分。
const EMISSION_FLOOR: f64 = -12.0;

/// 读音被敲错边、模糊音改过的字固定扣的分（乘权重前）。
const ALTERED_EMISSION: f64 = -4.0;

/// 语言模型不认识的字。
const UNKNOWN_LOG_PROB: f64 = -18.5;

/// 首位为未学过词库词时，至少有这么多汉字前文才放宽静态词频位置先验与二元 LM 权重，
/// 避免把单字 / 空前文噪音误当真实语境。
const UNLEARNED_CONTEXT_MIN_HAN: usize = 2;

/// 未学过词库词且有真实中文前文时，敲出读音那一组的语言模型与位置先验缩放：
/// 完整位置先验（-3.37 nat）会压死模型按长程语境判出的同音词；保留 0.25 位置先验作防噪平局保护、
/// 0.7 语言模型分兼顾局部搭配，已学词仍保持完整先验。
const UNLEARNED_CONTEXT_LM_SCALE: f64 = 0.7;
const UNLEARNED_CONTEXT_PRIOR_SCALE: f64 = 0.25;

/// 把 `text` 拉回前 [`SENTENCE_CANDIDATES`] 条：短输入时整句备选会把正确的词挤到后面，
/// 用户第一页看不到。只在它已经掉出去时挪（顶掉最后一条整句备选），已经在前面就不动。
fn keep_word_candidate_near_top(items: &mut Vec<Candidate>, text: &str) {
    let Some(index) = items.iter().position(|candidate| candidate.text == text) else {
        return;
    };
    if index < SENTENCE_CANDIDATES {
        return;
    }
    let candidate = items.remove(index);
    items.insert(SENTENCE_CANDIDATES - 1, candidate);
}

impl Engine {
    /// 接上或卸掉选词模型（后台线程随之起停）。
    pub fn set_choice_model(&mut self, model: Option<Arc<dyn ChoiceModel>>) {
        let wake = self.wake.clone();
        self.choice = model.map(|model| ChoiceRanker::new(model, wake));
        self.choice_done.set(0);
    }

    /// 换档，下一次查询就按新档比。
    pub fn set_choice_tier(&mut self, tier: ChoiceTier) {
        self.choice_tier = tier;
    }

    /// 接了选词模型。
    pub fn has_choice_model(&self) -> bool {
        self.choice.is_some()
    }

    /// 选词后台线程还有任务没收回。
    pub(super) fn choice_in_flight(&self) -> bool {
        self.choice
            .as_ref()
            .is_some_and(|choice| choice.worker.latest() > self.choice_done.get())
    }

    /// 全键拼音 / 形码 / 英文模式的模型输入：原始按键去掉 `'`；形码 z 模式去掉引导 `z`。
    pub(super) fn default_choice_keys(&self) -> String {
        let scope = self.composition.scope();
        if self.shape_z_mode() {
            scope.strip_prefix('z').unwrap_or(scope)
        } else {
            scope
        }
        .chars()
        .filter(|c| *c != '\'')
        .collect()
    }

    /// 查询的最后一步：这页有分就按模型重排，没分记下等壳来取。
    /// `keys` 是送模型的输入串：双拼会传展开 / 归一化后的拼音串，其他方案传原始按键。
    /// `corrections` 是这次查询的拼写纠正读法：纠正候选按纠正后的完整拼音对齐。
    pub(super) fn rerank_choices(
        &self,
        items: &mut Vec<Candidate>,
        keys: &str,
        corrections: &[crate::correction::Correction],
    ) {
        let Some(choice) = &self.choice else {
            return;
        };
        let english = self.english_mode;
        // 英文模式只比英文补全，和敲的一样的那个词留在原位；中文模式只比中文，夹在里面的英文词、快捷候选不动。
        //
        // 整句在重排前最多放 16 条供模型挑，会在重排后按长度截断。为避免这 16 条在
        // Balanced（window=9）/ Saver（window=5）下把紧跟整句块后的全覆盖词库词挤出窗口，
        // 这里先预留紧随整句块后的可对齐词级候选。
        let window = self.choice_tier.window();
        let correction_keys: Vec<String> = corrections
            .iter()
            .map(|correction| correction.segmentation.joined(""))
            .collect();
        let align_candidate = |candidate: &Candidate| -> Option<Vec<u32>> {
            match candidate.kind {
                CandidateKind::English if english && !candidate.text.eq_ignore_ascii_case(keys) => {
                    Some(choice.model.letter_units(keys))
                }
                CandidateKind::Chinese | CandidateKind::Sentence if !english => {
                    choice.model.align(keys, &candidate.syllables).or_else(|| {
                        correction_keys.iter().find_map(|corrected| {
                            choice.model.align(corrected, &candidate.syllables)
                        })
                    })
                }
                _ => None,
            }
        };
        let mut whole: Vec<(usize, Vec<u32>)> = Vec::new();
        if english {
            for (index, candidate) in items.iter().enumerate().take(window) {
                if let Some(units) = align_candidate(candidate) {
                    whole.push((index, units));
                }
            }
        } else {
            let mut extra_chinese: Vec<(usize, Vec<u32>)> = Vec::new();
            let trailing_words_start = items
                .iter()
                .position(|candidate| candidate.kind == CandidateKind::Sentence)
                .and_then(|first_sentence| {
                    items[first_sentence..]
                        .iter()
                        .position(|candidate| candidate.kind != CandidateKind::Sentence)
                        .map(|offset| first_sentence + offset)
                });
            let lead_syllables = items
                .iter()
                .find(|candidate| {
                    matches!(
                        candidate.kind,
                        CandidateKind::Chinese | CandidateKind::Sentence
                    )
                })
                .map_or(0, |candidate| candidate.syllables.len());
            if let Some(start) = trailing_words_start
                && start >= window
            {
                for (offset, candidate) in items[start..].iter().take(window).enumerate() {
                    if candidate.kind == CandidateKind::Chinese
                        && candidate.syllables.len() == lead_syllables
                        && let Some(units) = align_candidate(candidate)
                    {
                        extra_chinese.push((start + offset, units));
                        if extra_chinese.len() >= 3.min(window.saturating_sub(1)) {
                            break;
                        }
                    }
                }
            }
            let lead_budget = window.saturating_sub(extra_chinese.len());
            for (index, candidate) in items.iter().enumerate().take(lead_budget) {
                if let Some(units) = align_candidate(candidate) {
                    whole.push((index, units));
                }
            }
            whole.extend(extra_chinese);
        }
        // 短语输入的整句备选很容易把模型窗口占满，正确的词根本没进比较；把第一个盖住
        // 整段输入的词候选补进去，让模型能给它打分（保底只负责显示，这里才可能改 Top1）。
        let matches_keys = |syllables: &[String]| {
            cloudime_dictionary::syllables_match(keys, syllables)
                || correction_keys
                    .iter()
                    .any(|corrected| cloudime_dictionary::syllables_match(corrected, syllables))
        };
        let mut added_fallback = None;
        if !english
            && let Some((index, units)) = items
                .iter()
                .enumerate()
                .find(|(index, candidate)| {
                    candidate.kind == CandidateKind::Chinese
                        && fallback_length(candidate.syllables.len())
                        && matches_keys(&candidate.syllables)
                        && !whole.iter().any(|(seen, _)| seen == index)
                })
                .and_then(|(index, candidate)| {
                    choice
                        .model
                        .align(keys, &candidate.syllables)
                        .map(|units| (index, units))
                })
        {
            whole.push((index, units));
            added_fallback = Some(index);
        }
        if whole.len() < MIN_CANDIDATES {
            return;
        }
        let limit = self.choice_tier.context_chars(english);
        let context = match &self.rescoring_before {
            Some(before) => take_last_chars(before, limit),
            None => self.history.recent(limit).to_owned(),
        };
        let request = ChoiceRequest {
            context,
            typed: whole[0].1.clone(),
            texts: whole.iter().map(|(i, _)| items[*i].text.clone()).collect(),
        };
        let Some(logits) = choice.cached(&request) else {
            *choice.wanted.borrow_mut() = Some(request);
            return;
        };
        if logits.len() != whole.len() {
            return;
        }
        let log_probs = log_softmax(&logits);
        let lead = &items[whole[0].0];
        let aligned = |k: usize| whole[k].1 == request.typed;
        let has_peers = (1..whole.len()).any(aligned);
        let multi_sentence_pool = lead.syllables.len() >= ALTERNATE_MIN_SYLLABLES;
        // 1–2 音节后台只有单条整句，沿用「仅当另一读法词库词拿到过半概率时按词尺度比较」的规则，
        // 避免 1–2 字组句的负语言模型分翻倍压给同音词库词；3 音节及以上多路径池里有词库词
        // 与组句混排时统一按 1.0 尺度公平比较。
        let compare_as_words = !multi_sentence_pool
            && lead.kind == CandidateKind::Sentence
            && !has_peers
            && whole
                .iter()
                .zip(&log_probs)
                .any(|((index, units), probability)| {
                    *units != request.typed
                        && units.len() == request.typed.len()
                        && items[*index].kind == CandidateKind::Chinese
                        && *probability > -std::f64::consts::LN_2
                });
        let all_sentences = !english
            && whole
                .iter()
                .all(|(index, _)| items[*index].kind == CandidateKind::Sentence);
        let sent_display_cap = if english {
            WINDOW
        } else {
            crate::engine::query::sentence_display_limit(lead.syllables.len())
        };
        let sentence_count_before = |target_index: usize| {
            items[..target_index]
                .iter()
                .filter(|candidate| candidate.kind == CandidateKind::Sentence)
                .count()
        };
        let model = &*self.language_model;
        let previous = (!english)
            .then(|| last_word(&request.context, model))
            .flatten();
        let lead_reading = crate::engine::reading_choice_key(&lead.syllables);
        let lead_learned = !english
            && (self.choice_weight_with_reading(keys, &lead.text, lead_reading.as_deref()) > 0
                || self.learner.weight(&lead.text) > 0
                || corrections.iter().any(|correction| {
                    self.choice_weight_with_reading(
                        &correction.original,
                        &lead.text,
                        lead_reading.as_deref(),
                    ) > 0
                }));
        let context_han = request
            .context
            .chars()
            .filter(|c| ('\u{4e00}'..='\u{9fff}').contains(c))
            .count();
        let unlearned_word_with_context = !english
            && lead.kind == CandidateKind::Chinese
            && !lead_learned
            && context_han >= UNLEARNED_CONTEXT_MIN_HAN;
        let parts: Vec<(f64, f64, f64)> = (0..whole.len())
            .map(|k| {
                let rank = whole[k].0;
                let (language_model, prior) = if english {
                    (
                        0.0,
                        ENGLISH_RANK_WEIGHT * ENGLISH_RANK_LOG_PROB[rank.min(4)],
                    )
                } else {
                    let lm =
                        LM_WEIGHT * text_log_prob(previous.as_deref(), &request.texts[k], model);
                    let scale = if Some(rank) == added_fallback {
                        FALLBACK_TERMS_SCALE
                    } else if multi_sentence_pool {
                        if all_sentences {
                            SENTENCE_TERMS_SCALE
                        } else {
                            1.0
                        }
                    } else if lead.kind == CandidateKind::Sentence
                        && items[rank].kind == CandidateKind::Sentence
                        && !(k == 0 && compare_as_words)
                    {
                        SENTENCE_TERMS_SCALE
                    } else {
                        1.0
                    };
                    // 后台整句池超出前台展示上限的部分不占真实展示位置：紧随其后的词级候选
                    // 先验按截断后的位置算，而不是按 16 条池尾算。
                    let prior_rank = if items[rank].kind == CandidateKind::Chinese {
                        let excess = sentence_count_before(rank).saturating_sub(sent_display_cap);
                        rank.saturating_sub(excess)
                    } else {
                        rank
                    };
                    let (language_model, prior) = (
                        scale * lm,
                        scale * RANK_WEIGHT * CHINESE_RANK_LOG_PROB[prior_rank.min(WINDOW - 1)],
                    );
                    if unlearned_word_with_context && aligned(k) {
                        (
                            language_model * UNLEARNED_CONTEXT_LM_SCALE,
                            prior * UNLEARNED_CONTEXT_PRIOR_SCALE,
                        )
                    } else {
                        (language_model, prior)
                    }
                };
                (log_probs[k], language_model, prior)
            })
            .collect();
        let scores: Vec<f64> = parts
            .iter()
            .map(|&(model_score, language_model, prior)| model_score + language_model + prior)
            .collect();
        // 短语输入（4–8 音节）重排前最好的词候选：整句备选常把正确的词挤到第 4 位
        // （`不差毫厘` / `同一时间`），重排后至少把它保在前 3 条里。
        // 整句候选可能先占满模型窗口，所以这里扫完整列表；只记文本，下面的重排会挪动下标。
        let fallback = (!english && fallback_length(items[whole[0].0].syllables.len()))
            .then(|| {
                items
                    .iter()
                    .find(|candidate| {
                        candidate.kind == CandidateKind::Chinese
                            && matches_keys(&candidate.syllables)
                    })
                    .map(|candidate| candidate.text.clone())
            })
            .flatten();
        let compare = |&a: &usize, &b: &usize| scores[a].total_cmp(&scores[b]);
        let mut best = (0..scores.len()).max_by(compare).unwrap_or(0);
        // 只保护已经敲全、有多个同音候选的词库读法。组内仍按原分挑词，跨读法才合并
        // 同音词分摊的选词概率。补全词需要同时赢过该读法的模型概率和融合分。
        if !aligned(best)
            && has_peers
            && lead.kind == CandidateKind::Chinese
            && matches_keys(&lead.syllables)
        {
            let group = || (0..scores.len()).filter(|&k| aligned(k));
            let preferred = group().max_by(compare).unwrap_or(0);
            let mass = group().map(|k| log_probs[k].exp()).sum::<f64>().ln();
            let (_, language_model, prior) = parts[preferred];
            let combined = mass + language_model + prior;
            if log_probs[best] <= mass || scores[best] <= combined {
                best = preferred;
            }
        }
        // 在保持词级候选相对顺序不变的前提下，把重排窗口内其余整句也按融合总分降序排列，
        // 避免后续 `trim_sentence_alternates` 按长度截断时把模型真次优整句裁掉而留下更差的静态词图路径。
        let best_pos = whole[best].0;
        let mut sentence_order: Vec<usize> = (0..whole.len())
            .filter(|&k| k != best && items[whole[k].0].kind == CandidateKind::Sentence)
            .collect();
        sentence_order.sort_by(|&a, &b| scores[b].total_cmp(&scores[a]).then_with(|| a.cmp(&b)));
        let mut reordered = best != 0;
        if best != 0 {
            let candidate = items.remove(best_pos);
            items.insert(whole[0].0, candidate);
        }
        if sentence_order.len() >= 2 {
            let shifted = |k: usize| {
                let pos = whole[k].0;
                if best != 0 && pos < best_pos {
                    pos + 1
                } else {
                    pos
                }
            };
            let mut slots: Vec<usize> = sentence_order.iter().map(|&k| shifted(k)).collect();
            slots.sort_unstable();
            let reordered_items: Vec<Candidate> = sentence_order
                .iter()
                .map(|&k| items[shifted(k)].clone())
                .collect();
            if slots
                .iter()
                .zip(&reordered_items)
                .any(|(slot, candidate)| items[*slot].text != candidate.text)
            {
                reordered = true;
            }
            for (slot, candidate) in slots.into_iter().zip(reordered_items) {
                items[slot] = candidate;
            }
        }
        if reordered {
            self.last_rescored.set(true);
        }
        if let Some(text) = fallback {
            keep_word_candidate_near_top(items, &text);
        }
    }

    /// 这段音节的字分布（选词模型按音节出的），整句词图给路径上的字打分用。
    /// 算好了就给；`request_missing` 为真时把没算过的记下来，等壳停顿后送去后台，这次先不用。
    /// 比分 / 学习复盘等试探性转换传 `false`：只读缓存，免得为一批纠错变体把后台出字队列塞满。
    pub(in crate::engine) fn char_table(
        &self,
        patterns: &[cloudime_dictionary::SyllablePattern<'_>],
        request_missing: bool,
    ) -> Option<Arc<CharTable>> {
        let choice = self.choice.as_ref()?;
        let limit = self.choice_tier.context_chars(false);
        let context = match &self.rescoring_before {
            Some(before) => take_last_chars(before, limit),
            None => self.history.recent(limit).to_owned(),
        };
        let key = compose_key(&context, patterns);
        if let Some(table) = choice.table(&key) {
            return table;
        }
        if !request_missing {
            return None;
        }
        let mut wanted = choice.compose_wanted.borrow_mut();
        if !wanted.iter().any(|request| request.key == key) {
            wanted.push(ComposeRequest {
                key,
                context,
                syllables: patterns
                    .iter()
                    .map(|p| (p.text.to_owned(), p.complete))
                    .collect(),
            });
        }
        None
    }

    /// 查询开头：上一次查询记下、还没送出的出字请求作废，只留这次要的。
    pub(super) fn forget_stale_compose(&self) {
        if let Some(choice) = &self.choice {
            choice.compose_wanted.borrow_mut().clear();
        }
    }

    /// 有一页等着选词模型打分，或有输入等着出字。
    pub(super) fn choice_pending(&self) -> bool {
        self.choice.as_ref().is_some_and(|choice| {
            choice.wanted.borrow().is_some() || !choice.compose_wanted.borrow().is_empty()
        })
    }

    /// 把等着出字的输入、或等着的那页送去后台；都没有返回 `false`。
    pub(super) fn request_choice(&self) -> bool {
        let Some(choice) = &self.choice else {
            return false;
        };
        let compose: Vec<ComposeRequest> = choice.compose_wanted.borrow_mut().drain(..).collect();
        if !compose.is_empty() {
            choice.wanted.borrow_mut().take();
            choice.worker.submit(Job::Compose(compose));
            return true;
        }
        let Some(request) = choice.wanted.borrow_mut().take() else {
            return false;
        };
        choice.worker.submit(Job::Score(request));
        true
    }

    /// 收后台打好的分与字分布；最近一次请求的到了返回 `true`。
    pub(super) fn poll_choice(&self) -> bool {
        let Some(choice) = &self.choice else {
            return false;
        };
        let latest = choice.worker.latest();
        let mut updated = false;
        while let Some((serial, finished)) = choice.worker.poll() {
            // 先记收到的序号：就算这份结果坏了（长度不对），这个任务也算收过了。
            self.choice_done.set(self.choice_done.get().max(serial));
            match finished {
                Finished::Scored {
                    request, logits, ..
                } => {
                    if logits.len() != request.texts.len() {
                        continue;
                    }
                    *choice.scored.borrow_mut() = Some((request, logits));
                }
                Finished::Composed(tables) => {
                    for (key, table) in tables {
                        choice.insert_table(key, table);
                    }
                }
            }
            updated |= serial == latest;
        }
        updated
    }
}

/// 词 `text`（从第 `start` 个音节起，读音 `syllables`）在字分布里的得分，乘 [`EMISSION_WEIGHT`]。
pub(in crate::engine) fn char_emission(
    table: &CharTable,
    patterns: &[cloudime_dictionary::SyllablePattern<'_>],
    start: usize,
    text: &str,
    syllables: &[String],
) -> f64 {
    text.chars()
        .enumerate()
        .map(|(offset, ch)| {
            let slot = start + offset;
            let as_typed = match (patterns.get(slot), syllables.get(offset)) {
                (Some(typed), Some(reading)) => {
                    if typed.initial || !typed.group.is_empty() {
                        typed.accepts(reading)
                    } else {
                        cloudime_dictionary::matches_syllable(typed.text, reading, typed.complete)
                    }
                }
                _ => false,
            };
            if !as_typed {
                return ALTERED_EMISSION;
            }
            table
                .relative(slot, ch)
                .map_or(EMISSION_FLOOR, f64::from)
                .max(EMISSION_FLOOR)
        })
        .sum::<f64>()
        * EMISSION_WEIGHT
}

/// 字分布的缓存键：前文与音节串（敲全的音节后跟 `|`，没敲全的跟 `~`）。
fn compose_key(context: &str, patterns: &[cloudime_dictionary::SyllablePattern<'_>]) -> String {
    let mut key = String::with_capacity(context.len() + 8 * patterns.len());
    key.push_str(context);
    key.push('\x01');
    for pattern in patterns {
        if pattern.initial {
            key.push('^');
        } else if !pattern.group.is_empty() {
            key.push('#');
            for member in pattern.group {
                key.push_str(cloudime_dictionary::canonical_syllable(member));
                key.push(',');
            }
            key.push(';');
        }
        key.push_str(pattern.text);
        key.push(if pattern.complete { '|' } else { '~' });
    }
    key
}

fn log_softmax(logits: &[f32]) -> Vec<f64> {
    let max = logits.iter().copied().fold(f32::NEG_INFINITY, f32::max) as f64;
    let sum: f64 = logits.iter().map(|&l| (l as f64 - max).exp()).sum();
    logits.iter().map(|&l| l as f64 - max - sum.ln()).collect()
}

/// 上文最后一个词（按语言模型切词）；上文不是以汉字结尾就当句首。
fn last_word(context: &str, model: &dyn LanguageModel) -> Option<String> {
    let last = context.chars().next_back()?;
    if !sentence::is_han(last) {
        return None;
    }
    sentence::segment_text(context, model)?
        .into_iter()
        .next_back()?
        .into_iter()
        .next_back()
}

fn text_log_prob(previous: Option<&str>, text: &str, model: &dyn LanguageModel) -> f64 {
    let Some(clauses) = sentence::segment_text(text, model) else {
        return 0.0;
    };
    let mut previous = previous.map(str::to_owned);
    let mut total = 0.0;
    for clause in clauses {
        for word in clause {
            total += model
                .log_prob(previous.as_deref(), &word)
                .unwrap_or(UNKNOWN_LOG_PROB);
            previous = Some(word);
        }
    }
    total
}
