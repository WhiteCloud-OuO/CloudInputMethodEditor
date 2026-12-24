//! 词图上的最优路径：bigram Viterbi + 束搜索。
//!
//! 状态只按前一个词分（束宽内），个人三元要的前二词取前驱节点的回指（它那条最优路径上的前一个词）：
//! 不扩状态，代价是三元上下文是近似的，个人数据量下够用。

use std::collections::HashSet;

use cloudime_dictionary::{Dictionary, Match, SyllablePattern};

use super::{
    ABBREVIATED_SPAN_CANDIDATES, BEAM_WIDTH, Context, Conversion, LanguageModel,
    MAX_WORD_SYLLABLES, MIN_PARTIAL_LETTERS, Personal, SPAN_CANDIDATES, SentenceWord, SpanCache,
    SpanWord, fallback_log_prob, transition_log_prob,
};
use crate::ranking::association_factor;

/// 词库里没有的孤立音节（罕见音节没有单字）按这个 log 概率兜底，让路径总能走通。
const UNKNOWN_LOG_PROB: f64 = -30.0;

/// 一条部分路径的末尾节点。
struct Node {
    /// 这个词从第几个音节开始。
    start: usize,

    /// 词。
    text: String,

    /// 词的音节。
    syllables: Vec<String>,

    /// 到此为止的累计得分。
    score: f64,

    /// 累计得分里静态模型的部分（见 `Conversion::static_score`）。
    static_score: f64,

    /// 前驱在 `nodes[start]` 里的下标；`start == 0` 时无意义。
    back: usize,

    /// 是占位音节。
    placeholder: bool,

    /// 到此为止路径上模糊音 / 敲错变体的代价之和（已从 `score` 里扣掉，另记一份给调用方判断路径是不是原样）。
    penalty: f64,

    /// 到此为止路径词权重的对数之和（见 `Conversion::log_weight`）。
    log_weight: f64,

    /// 这个词不在语言模型里时的兜底 log 概率：拼接备选时给它换个前词重算转移（见 [`splice`]）。
    fallback: f64,
}

mod diverse;
mod splice;

/// 这么多音节以上才拼接备选（见 [`splice`]）：短句的 n-best 本来就覆盖得到各处。
const MIN_SPLICED_SYLLABLES: usize = 13;

/// 要 16 条整句时每个词留这么多条来路。
const NBEST_HISTORIES: usize = 4;

/// 把音节序列转成最可能的词序列。`positions` 每个位置是若干写法（第一种是敲的，其余是模糊音 / 敲错变体），
/// `cost(位置, 命中的音节)` 是那个位置命中这种写法要扣的分（敲的原样 0），
/// `weight` 是用户选择次数，`personal` 是个人 n-gram 与插值参数（没有个人数据就传 [`Personal::NONE`]），`cache` 是格子候选的缓存
/// （调用方保证它与词库、`weight`、`personal`、`cost` 一致，这些一变就清）。
///
/// 简拼位置（`w x q`）按前缀取词：每个格子的候选会多得多，由语言模型在路径上分辨。
/// 全拼句子末尾的前缀太短时不算它（多半是没打完的音节）；前面已有简拼的句子里末尾单字母就是一个音节。
pub fn convert(
    dictionaries: &[&Dictionary],
    positions: &[Vec<SyllablePattern<'_>>],
    model: &dyn LanguageModel,
    personal: Personal<'_>,
    weight: impl Fn(&str) -> u32,
    cost: impl Fn(usize, &str) -> f64,
    cache: &mut SpanCache,
) -> Option<Conversion> {
    convert_with(
        dictionaries,
        positions,
        false,
        model,
        personal,
        weight,
        cost,
        cache,
    )
}

/// 同 [`convert`]，但全拼句子末尾的单字母也当一个音节读（`huo z…` → 或者）：
/// 给「整段拼音读法」与别的读法比分用，比分要两边覆盖同样多的字母。
pub fn convert_whole(
    dictionaries: &[&Dictionary],
    positions: &[Vec<SyllablePattern<'_>>],
    model: &dyn LanguageModel,
    personal: Personal<'_>,
    weight: impl Fn(&str) -> u32,
    cost: impl Fn(usize, &str) -> f64,
    cache: &mut SpanCache,
) -> Option<Conversion> {
    convert_with(
        dictionaries,
        positions,
        true,
        model,
        personal,
        weight,
        cost,
        cache,
    )
}

/// [`convert`] 与 [`convert_whole`] 的共同实现，`keep_partial` 选哪种；只要最优的一条。
#[allow(clippy::too_many_arguments)]
pub fn convert_with(
    dictionaries: &[&Dictionary],
    positions: &[Vec<SyllablePattern<'_>>],
    keep_partial: bool,
    model: &dyn LanguageModel,
    personal: Personal<'_>,
    weight: impl Fn(&str) -> u32,
    cost: impl Fn(usize, &str) -> f64,
    cache: &mut SpanCache,
) -> Option<Conversion> {
    convert_paths(
        dictionaries,
        positions,
        keep_partial,
        1,
        model,
        personal,
        weight,
        cost,
        cache,
    )
    .into_iter()
    .next()
}

/// 得分最高的前 `k` 条路径（最多束宽条，按得分降序，文本相同的只留一条）：给重打分用。
#[allow(clippy::too_many_arguments)]
pub fn convert_paths(
    dictionaries: &[&Dictionary],
    positions: &[Vec<SyllablePattern<'_>>],
    keep_partial: bool,
    k: usize,
    model: &dyn LanguageModel,
    personal: Personal<'_>,
    weight: impl Fn(&str) -> u32,
    cost: impl Fn(usize, &str) -> f64,
    cache: &mut SpanCache,
) -> Vec<Conversion> {
    convert_paths_with_emission(
        dictionaries,
        positions,
        keep_partial,
        k,
        model,
        personal,
        weight,
        cost,
        |_, _, _| 0.0,
        cache,
    )
}

/// 同上，额外给每个候选词加一笔「字分布」分（选词模型按音节出的字概率）：
/// `emission(start, text, syllables)` 返回这笔分，直接加进路径分（不进 `static_score`）。
#[allow(clippy::too_many_arguments)]
pub fn convert_paths_with_emission(
    dictionaries: &[&Dictionary],
    positions: &[Vec<SyllablePattern<'_>>],
    keep_partial: bool,
    k: usize,
    model: &dyn LanguageModel,
    personal: Personal<'_>,
    weight: impl Fn(&str) -> u32,
    cost: impl Fn(usize, &str) -> f64,
    emission: impl Fn(usize, &str, &[String]) -> f64,
    cache: &mut SpanCache,
) -> Vec<Conversion> {
    let Some((last, head)) = positions.split_last() else {
        return Vec::new();
    };
    let Some(&last) = last.first() else {
        return Vec::new();
    };
    let abbreviated_head = head.iter().any(|p| p.first().is_none_or(|t| !t.complete));
    let positions = if keep_partial
        || last.complete
        || abbreviated_head
        || last.text.len() >= MIN_PARTIAL_LETTERS
    {
        positions
    } else {
        head
    };
    let n = positions.len();
    if n == 0 || k == 0 {
        return Vec::new();
    }
    // 只要 1 条（单候选、纠错比分）时每个词只留最优的一条来路（经典 Viterbi）；
    // 需要多条备选整句（k > 1）时每个词保留前 NBEST_HISTORIES.min(k) 条来路、束宽同比放大，
    // 否则共享同一个结尾词、前缀不同的整句在 DP 阶段就会被剪光。
    let histories = if k > 1 && BEAM_WIDTH > 1 {
        NBEST_HISTORIES.min(k)
    } else {
        1
    };
    let total: f64 = dictionaries
        .iter()
        .map(|d| d.total_frequency() as f64)
        .sum::<f64>()
        .max(1.0);
    let log_total = total.ln();

    // nodes[i]：覆盖前 i 个音节、以某个词结尾的部分路径；nodes[0] 是虚拟起点
    let mut nodes: Vec<Vec<Node>> = (0..=n).map(|_| Vec::new()).collect();
    nodes[0].push(Node {
        start: 0,
        text: String::new(),
        syllables: Vec::new(),
        score: 0.0,
        static_score: 0.0,
        back: 0,
        placeholder: false,
        penalty: 0.0,
        log_weight: 0.0,
        fallback: 0.0,
    });
    for start in 0..n {
        prune(&mut nodes[start], histories);
        if nodes[start].is_empty() {
            continue;
        }
        let mut any = false;
        for end in start + 1..=n.min(start + MAX_WORD_SYLLABLES) {
            let span = &positions[start..end];
            let hits = cache.get_or_insert_with(SpanCache::key(span), || {
                span_candidates(dictionaries, span, start, personal, &weight, &cost)
            });
            if hits.is_empty() {
                continue;
            }
            any = true;
            for hit in hits.iter() {
                let word_weight = (f64::from(hit.frequency)
                    * (1.0 + f64::from(weight(&hit.text)))
                    * association_factor(&hit.text, hit.syllables.len()))
                .max(1.0);
                let fallback = fallback_log_prob(hit.frequency, log_total);
                let emitted = emission(start, &hit.text, &hit.syllables);
                for (score, back) in predecessors(
                    &nodes, start, &hit.text, model, personal, fallback, histories,
                ) {
                    let (penalty, static_score, previous_log_weight) = {
                        let previous = &nodes[start][back];
                        let penalty = previous.penalty + hit.penalty;
                        let static_step = model
                            .log_prob((start > 0).then_some(previous.text.as_str()), &hit.text)
                            .unwrap_or(fallback);
                        (
                            penalty,
                            previous.static_score + static_step,
                            previous.log_weight,
                        )
                    };
                    nodes[end].push(Node {
                        start,
                        text: hit.text.clone(),
                        syllables: hit.syllables.clone(),
                        score: score - hit.penalty + emitted,
                        static_score,
                        back,
                        placeholder: false,
                        penalty,
                        log_weight: previous_log_weight + word_weight.ln(),
                        fallback,
                    });
                }
            }
        }
        // 这个音节连单字都查不到：用音节本身占位，别让整句断掉
        if !any {
            let text = positions[start][0].text;
            let (score, back) = best_predecessor(
                &nodes,
                start,
                text,
                &NoModel,
                Personal::NONE,
                UNKNOWN_LOG_PROB,
            );
            let penalty = nodes[start][back].penalty;
            let static_score = nodes[start][back].static_score + UNKNOWN_LOG_PROB;
            let log_weight = nodes[start][back].log_weight;
            nodes[start + 1].push(Node {
                start,
                text: text.to_owned(),
                syllables: vec![text.to_owned()],
                score,
                static_score,
                back,
                placeholder: true,
                penalty,
                log_weight,
                fallback: UNKNOWN_LOG_PROB,
            });
        }
    }
    prune(&mut nodes[n], histories);
    if nodes[n].is_empty() {
        return Vec::new();
    }
    let mut paths: Vec<Conversion> = Vec::with_capacity(k.min(nodes[n].len()));
    for index in 0..nodes[n].len() {
        if paths.len() >= k {
            break;
        }
        let conversion = backtrack(&nodes, n, index);
        if !paths.iter().any(|p| p.text == conversion.text) {
            paths.push(conversion);
        }
    }
    if histories > 1 && n >= MIN_SPLICED_SYLLABLES {
        paths.extend(splice::spliced(&nodes, n, k, model, personal));
        paths.sort_by(|a, b| b.score.total_cmp(&a.score));
        let mut seen = HashSet::new();
        paths.retain(|p| seen.insert(p.text.clone()));
        diverse::spread(&mut paths);
        paths.truncate(k);
    }
    paths
}

/// 从 `nodes[position][index]` 回溯出整条路径。
fn backtrack(nodes: &[Vec<Node>], mut position: usize, mut index: usize) -> Conversion {
    let score = nodes[position][index].score;
    let static_score = nodes[position][index].static_score;
    let penalty = nodes[position][index].penalty;
    let log_weight = nodes[position][index].log_weight;
    let mut words: Vec<SentenceWord> = Vec::new();
    while position > 0 {
        let node = &nodes[position][index];
        words.push(SentenceWord {
            text: node.text.clone(),
            syllables: node.syllables.clone(),
            placeholder: node.placeholder,
        });
        position = node.start;
        index = node.back;
    }
    words.reverse();
    let mut text = String::new();
    let mut syllables = Vec::new();
    for word in &words {
        text.push_str(&word.text);
        syllables.extend(word.syllables.iter().cloned());
    }
    Conversion {
        text,
        syllables,
        words,
        score,
        static_score,
        penalty,
        log_weight,
        neural_factor: 1.0,
    }
}

/// 占位音节不问语言模型。
struct NoModel;

impl LanguageModel for NoModel {
    fn log_prob(&self, _previous: Option<&str>, _word: &str) -> Option<f64> {
        None
    }
}

/// 一个格子里的候选词：所有词库的精确命中，按词频（加用户选择次数与个人出现次数，替代写法命中的按代价打折）取前几个。
/// 个人次数只在这里保证用户常用的同音词进得了格子，不进路径打分（那是 n-gram 的事）；
/// 打折让敲错变体命中的词只在原样命中不够多时才进格子，而常用词（关系）即使打折也留得住。
/// 格子里有简拼位置时命中的是一大片不同读音的词，多留一些让语言模型去挑。
fn span_candidates(
    dictionaries: &[&Dictionary],
    span: &[Vec<SyllablePattern<'_>>],
    start: usize,
    personal: Personal<'_>,
    weight: &impl Fn(&str) -> u32,
    cost: &impl Fn(usize, &str) -> f64,
) -> Vec<SpanWord> {
    let alternatives = span.iter().any(|p| p.len() > 1);
    let penalty_of = |m: &Match<'_>| {
        if !alternatives {
            return 0.0;
        }
        m.syllables()
            .enumerate()
            .map(|(index, syllable)| cost(start + index, syllable))
            .sum::<f64>()
    };
    // 跨词库去重：同一个 text 在靠前的词库里命中过，后面的词库就不再收（靠前优先）；
    // 同一本词库内部的重复照收，最后随 score 排序用 dedup_by 处理（保留分数最高的那条）。
    let mut hits: Vec<Match<'_>> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    for dictionary in dictionaries {
        let found = dictionary.lookup_exact_alt(span);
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
    // 得分先算好再排：单字母简拼的格子能命中几千条，比较器里每次查两张表会让排序占掉十几毫秒
    let mut scored: Vec<(f64, f64, Match<'_>)> = hits
        .into_iter()
        .map(|m| {
            let count = weight(m.text) + personal.count(m.text);
            let penalty = penalty_of(&m);
            let score = f64::from(m.frequency) * (1.0 + f64::from(count)) * (-penalty).exp();
            (score, penalty, m)
        })
        .collect();
    scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    scored.dedup_by(|a, b| a.2.text == b.2.text);
    let abbreviated = span.iter().any(|p| p.iter().any(|t| !t.complete));
    scored.truncate(if abbreviated {
        ABBREVIATED_SPAN_CANDIDATES
    } else {
        SPAN_CANDIDATES
    });
    scored
        .into_iter()
        .map(|(_, penalty, hit)| SpanWord {
            text: hit.text.to_owned(),
            syllables: hit.syllables().map(str::to_owned).collect(),
            frequency: hit.frequency,
            penalty,
        })
        .collect()
}

/// 在 `nodes[start]` 的前驱里挑让 `word` 得分最高的前 `histories` 条，按得分降序返回 (累计得分, 前驱下标)。
fn predecessors(
    nodes: &[Vec<Node>],
    start: usize,
    word: &str,
    model: &dyn LanguageModel,
    personal: Personal<'_>,
    fallback: f64,
    histories: usize,
) -> Vec<(f64, usize)> {
    if histories == 1 {
        return vec![best_predecessor(
            nodes, start, word, model, personal, fallback,
        )];
    }
    let mut all: Vec<(f64, usize)> = (0..nodes[start].len())
        .map(|index| {
            let score = nodes[start][index].score
                + transition_log_prob(
                    model,
                    personal,
                    predecessor_context(nodes, start, index),
                    word,
                    fallback,
                );
            (score, index)
        })
        .collect();
    all.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    all.truncate(histories);
    all
}

/// `nodes[start][index]` 作前驱时的上下文：前词是它，前二词是它的回指。
fn predecessor_context(nodes: &[Vec<Node>], start: usize, index: usize) -> Context<'_> {
    if start == 0 {
        return Context::START;
    }
    let previous = &nodes[start][index];
    Context {
        previous: Some(previous.text.as_str()),
        earlier: (previous.start > 0).then(|| nodes[previous.start][previous.back].text.as_str()),
    }
}

/// 在 `nodes[start]` 的前驱里挑让 `word` 得分最高的那条，返回 (累计得分, 前驱下标)。
/// 转移概率先问静态模型（不认识就用词库兜底值），再与个人 n-gram 插值；前二词是前驱自己的前驱（回指）。
fn best_predecessor(
    nodes: &[Vec<Node>],
    start: usize,
    word: &str,
    model: &dyn LanguageModel,
    personal: Personal<'_>,
    fallback: f64,
) -> (f64, usize) {
    let mut best = (f64::NEG_INFINITY, 0);
    for (index, previous) in nodes[start].iter().enumerate() {
        let context = if start == 0 {
            Context::START
        } else {
            Context {
                previous: Some(previous.text.as_str()),
                earlier: (previous.start > 0)
                    .then(|| nodes[previous.start][previous.back].text.as_str()),
            }
        };
        let score = previous.score + transition_log_prob(model, personal, context, word, fallback);
        if score > best.0 {
            best = (score, index);
        }
    }
    best
}

/// 按得分降序只留「束宽 × 来路数」条；同一个词（同起点同文本）最多留 `histories` 条来路。
fn prune(nodes: &mut Vec<Node>, histories: usize) {
    nodes.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    if histories > 1 {
        let mut seen: std::collections::HashMap<(usize, String), usize> =
            std::collections::HashMap::new();
        nodes.retain(|node| {
            let count = seen.entry((node.start, node.text.clone())).or_default();
            *count += 1;
            *count <= histories
        });
    }
    nodes.truncate(BEAM_WIDTH * histories);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sentence::{NoLanguageModel, UserNgram};

    const SAMPLE: &str = "我\two\t900000\n想\txiang\t500000\n去\tqu\t400000\n吃\tchi\t300000\n饭\tfan\t200000\n\
        吃饭\tchi fan\t100000\n我想\two xiang\t600000\n翔\txiang\t3000\n区\tqu\t100000\n卧\two\t2000\n\
        开发\tkai fa\t9000\n开\tkai\t20000\n发\tfa\t30000\n开放\tkai fang\t20000\n";

    fn complete<'a>(syllables: &[&'a str]) -> Vec<Vec<SyllablePattern<'a>>> {
        syllables
            .iter()
            .map(|s| vec![SyllablePattern::complete(s)])
            .collect()
    }

    fn unigram(
        dictionary: &Dictionary,
        patterns: &[Vec<SyllablePattern<'_>>],
    ) -> Option<Conversion> {
        convert(
            &[dictionary],
            patterns,
            &NoLanguageModel,
            Personal::NONE,
            |_| 0,
            |_, _| 0.0,
            &mut SpanCache::default(),
        )
    }

    #[test]
    fn picks_common_words_over_characters() {
        let dictionary = Dictionary::parse(SAMPLE).unwrap();
        let patterns = complete(&["wo", "xiang", "qu", "chi", "fan"]);
        let conversion = unigram(&dictionary, &patterns).unwrap();
        assert_eq!(conversion.text, "我想去吃饭");
        assert_eq!(conversion.word_count(), 3); // 我想 / 去 / 吃饭
        assert_eq!(conversion.words[0].text, "我想");
        assert_eq!(conversion.words[0].syllables, ["wo", "xiang"]);
        assert_eq!(conversion.syllables.len(), 5);
    }

    #[test]
    fn long_inputs_get_multiple_paths_with_splice() {
        let dictionary = Dictionary::parse("啊\ta\t100\n呵\ta\t100\n").unwrap();
        let syllables = vec!["a"; 14];
        let patterns = complete(&syllables);
        let paths = convert_paths(
            &[&dictionary],
            &patterns,
            false,
            16,
            &NoLanguageModel,
            Personal::NONE,
            |_| 0,
            |_, _| 0.0,
            &mut SpanCache::default(),
        );
        assert!(paths.len() > 1, "长输入应拼出多条整句路径");
        assert!(paths.iter().all(|path| path.syllables.len() == 14));
    }

    #[test]
    fn user_counts_scale_the_sentence_weight_but_not_path_selection() {
        let dictionary = Dictionary::parse(SAMPLE).unwrap();
        // 单个词：几何平均就是它的词权重 = 词频 ×(1+用户次数)
        let patterns = complete(&["wo"]);
        let weight = |count: u32| {
            convert(
                &[&dictionary],
                &patterns,
                &NoLanguageModel,
                Personal::NONE,
                |t| if t == "我" { count } else { 0 },
                |_, _| 0.0,
                &mut SpanCache::default(),
            )
            .unwrap()
            .weight()
        };
        assert!((weight(0) - 900_000.0).abs() < 1.0);
        assert!((weight(3) - 900_000.0 * 4.0).abs() < 1.0);
        // 两词路径：我 900000、去 400000 的几何平均 = 600000
        let patterns = complete(&["wo", "qu"]);
        let conversion = unigram(&dictionary, &patterns).unwrap();
        assert_eq!(conversion.text, "我去");
        assert!((conversion.weight() - 600_000.0).abs() < 1.0);
        // 个人次数不再改路径选择（只进整句权重）：选 区 再多次，最优路径仍是 我去
        let patterns = complete(&["wo", "qu"]);
        let lifted = convert(
            &[&dictionary],
            &patterns,
            &NoLanguageModel,
            Personal::NONE,
            |t| if t == "区" { 1000 } else { 0 },
            |_, _| 0.0,
            &mut SpanCache::default(),
        )
        .unwrap();
        assert_eq!(lifted.text, "我去");
    }

    #[test]
    fn partial_last_syllable_of_a_full_pinyin_sentence() {
        let dictionary = Dictionary::parse(SAMPLE).unwrap();
        let mut patterns = complete(&["wo", "xiang"]);
        patterns.push(vec![SyllablePattern::prefix("ka")]);
        assert_eq!(unigram(&dictionary, &patterns).unwrap().text, "我想开");
        // 全拼句子末尾的单字母多半是没打完的音节，不参与
        let mut patterns = complete(&["wo", "xiang"]);
        patterns.push(vec![SyllablePattern::prefix("k")]);
        assert_eq!(unigram(&dictionary, &patterns).unwrap().text, "我想");
    }

    fn abbreviated<'a>(letters: &[&'a str]) -> Vec<Vec<SyllablePattern<'a>>> {
        letters
            .iter()
            .map(|s| vec![SyllablePattern::prefix(s)])
            .collect()
    }

    #[test]
    fn abbreviated_sentences_convert_by_prefix() {
        let dictionary = Dictionary::parse(SAMPLE).unwrap();
        // 全简拼：每个格子按前缀取词，末尾单字母也是一个音节
        let conversion = unigram(&dictionary, &abbreviated(&["w", "x", "q"])).unwrap();
        assert_eq!(conversion.text, "我想去");
        assert_eq!(conversion.syllables, ["wo", "xiang", "qv"]);
        assert_eq!(conversion.words[0].text, "我想");
        // 简拼与全拼混用
        let patterns = [
            vec![SyllablePattern::prefix("w")],
            vec![SyllablePattern::complete("xiang")],
            vec![SyllablePattern::prefix("q")],
            vec![SyllablePattern::prefix("c")],
            vec![SyllablePattern::prefix("f")],
        ];
        assert_eq!(unigram(&dictionary, &patterns).unwrap().text, "我想去吃饭");
        // 简拼位置按前缀取词：`f` 既是 fa 也是 fang，词频高的 开放 胜出
        let conversion = unigram(&dictionary, &abbreviated(&["k", "f"])).unwrap();
        assert_eq!(conversion.text, "开放");
        assert!(!conversion.has_placeholder());
    }

    /// 只认 `我 → 翔` 的假模型下，简拼 `w x` 也该听语言模型的。
    #[test]
    fn language_model_decides_abbreviated_homophones() {
        let dictionary = Dictionary::parse(SAMPLE).unwrap();
        let patterns = abbreviated(&["w", "x"]);
        let conversion = convert(
            &[&dictionary],
            &patterns,
            &XiangModel,
            Personal::NONE,
            |_| 0,
            |_, _| 0.0,
            &mut SpanCache::default(),
        )
        .unwrap();
        assert_eq!(conversion.text, "我翔");
    }

    #[test]
    fn unknown_syllables_are_kept_as_pinyin() {
        let dictionary = Dictionary::parse(SAMPLE).unwrap();
        let patterns = complete(&["wo", "zhuang", "qu"]);
        let conversion = unigram(&dictionary, &patterns).unwrap();
        assert_eq!(conversion.text, "我zhuang去");
        assert!(conversion.has_placeholder());
        assert!(conversion.words.iter().filter(|w| w.placeholder).count() == 1);
    }

    /// 只认 `我 → 翔` 的假模型：bigram 应该压过一元词频。
    struct XiangModel;

    impl LanguageModel for XiangModel {
        fn log_prob(&self, previous: Option<&str>, word: &str) -> Option<f64> {
            match (previous, word) {
                (Some("我"), "翔") => Some(-2.0),
                (Some("我"), "想") => Some(-8.0),
                (None, "我") => Some(-1.0),
                _ => None,
            }
        }
    }

    #[test]
    fn language_model_decides_between_homophones() {
        let dictionary = Dictionary::parse(SAMPLE).unwrap();
        let patterns = complete(&["wo", "xiang"]);
        let conversion = convert(
            &[&dictionary],
            &patterns,
            &XiangModel,
            Personal::NONE,
            |_| 0,
            |_, _| 0.0,
            &mut SpanCache::default(),
        )
        .unwrap();
        assert_eq!(conversion.text, "我翔");
        assert_eq!(conversion.word_count(), 2);
    }

    #[test]
    fn personal_ngram_overrides_static_model_after_two_selections() {
        let dictionary = Dictionary::parse(SAMPLE).unwrap();
        let patterns = complete(&["wo", "xiang"]);
        let mut personal = UserNgram::default();
        let text = |personal: &UserNgram| {
            convert(
                &[&dictionary],
                &patterns,
                &XiangModel,
                Personal::new(Some(personal)),
                |_| 0,
                |_, _| 0.0,
                &mut SpanCache::default(),
            )
            .unwrap()
            .text
        };
        assert_eq!(text(&personal), "我翔");
        // 静态模型给 翔 的是很强的 bigram（P ≈ 0.14）：用户选过一次 我 → 想 翻不过（防误选），两次就翻。
        // 静态证据越弱（P 越小），个人偏好翻过来得越早。
        personal.record(Context::START, "我");
        personal.record(Context::after("我"), "想");
        assert_eq!(text(&personal), "我翔");
        personal.record(Context::START, "我");
        personal.record(Context::after("我"), "想");
        assert_eq!(text(&personal), "我想");
    }

    /// 三元上下文来自前驱的回指：「我想」后面的 去 / 区 由用户在「我想」后选过什么决定，
    /// 而「卧想」后面（回指不同）拿不到这条三元。
    #[test]
    fn trigram_context_comes_from_the_predecessor_chain() {
        let dictionary = Dictionary::parse(SAMPLE).unwrap();
        let patterns = complete(&["wo", "xiang", "qu"]);
        let convert_with = |personal: &UserNgram| {
            convert(
                &[&dictionary],
                &patterns,
                &NoLanguageModel,
                Personal::new(Some(personal)),
                |_| 0,
                |_, _| 0.0,
                &mut SpanCache::default(),
            )
            .unwrap()
        };
        let mut personal = UserNgram::default();
        // 一元下 我想去（我想 是一个词）
        assert_eq!(convert_with(&personal).text, "我想去");
        // 用户在 我 → 想 之后选过 区：三元 (我, 想) → 区 把 区 抬过 去，路径改走 我 / 想 / 区
        for _ in 0..4 {
            personal.record(Context::START, "我");
            personal.record(Context::after("我"), "想");
            personal.record(Context::after_two("我", "想"), "区");
        }
        let conversion = convert_with(&personal);
        assert_eq!(conversion.text, "我想区");
        assert_eq!(conversion.word_count(), 3);
    }

    #[test]
    fn cached_spans_give_the_same_sentence_and_only_new_spans_are_computed() {
        let dictionary = Dictionary::parse(SAMPLE).unwrap();
        let mut cache = SpanCache::default();
        let run = |cache: &mut SpanCache, syllables: &[&str]| {
            let patterns = complete(syllables);
            convert(
                &[&dictionary],
                &patterns,
                &NoLanguageModel,
                Personal::NONE,
                |_| 0,
                |_, _| 0.0,
                cache,
            )
            .unwrap()
            .text
        };
        let fresh = run(&mut cache, &["wo", "xiang", "qu", "chi"]);
        let before = cache.len();
        // 多敲一个音节：只新增以它结尾的格子
        let extended = run(&mut cache, &["wo", "xiang", "qu", "chi", "fan"]);
        assert_eq!(extended, "我想去吃饭");
        assert!(cache.len() > before);
        assert!(cache.len() - before <= MAX_WORD_SYLLABLES);
        // 再算一遍全部命中缓存，结果一致
        let again = cache.len();
        assert_eq!(run(&mut cache, &["wo", "xiang", "qu", "chi"]), fresh);
        assert_eq!(cache.len(), again);
    }

    /// 靠前词库的同名条目优先：同一个词在靠后词库里词频高得多、读法不同，词图里仍只收靠前那本的那条。
    #[test]
    fn earlier_dictionary_wins_across_duplicates() {
        let base = Dictionary::parse("重开\tzhong kai\t100\n").unwrap();
        let extra = Dictionary::parse("重开\tzong kai\t999999\n").unwrap();
        let patterns = abbreviated(&["z", "k"]);
        let conversion = convert(
            &[&base, &extra],
            &patterns,
            &NoLanguageModel,
            Personal::NONE,
            |_| 0,
            |_, _| 0.0,
            &mut SpanCache::default(),
        )
        .unwrap();
        assert_eq!(conversion.text, "重开");
        assert_eq!(conversion.words[0].syllables, ["zhong", "kai"]);
    }

    /// 敲错变体是带代价的边：`gan xi` 在 `gan` 位多一种写法 `guan`（代价 4.5），原样凑不出像样的句子时 关系 胜出，
    /// 原样本身说得通（`gan xie` 感谢）时代价让它输。
    #[test]
    fn typo_alternatives_are_penalized_edges() {
        let dictionary = Dictionary::parse(
            "关系\tguan xi\t500000\n干\tgan\t20000\n洗\txi\t10000\n感谢\tgan xie\t300000\n关\tguan\t30000\n谢\txie\t5000\n",
        )
        .unwrap();
        let cost = |index: usize, syllable: &str| {
            if index == 0 && syllable == "guan" {
                4.5
            } else {
                0.0
            }
        };
        let run = |positions: Vec<Vec<SyllablePattern<'_>>>| {
            convert(
                &[&dictionary],
                &positions,
                &NoLanguageModel,
                Personal::NONE,
                |_| 0,
                cost,
                &mut SpanCache::default(),
            )
            .unwrap()
        };
        let with_typo = |second: &'static str| {
            vec![
                vec![
                    SyllablePattern::complete("gan"),
                    SyllablePattern::complete("guan"),
                ],
                vec![SyllablePattern::complete(second)],
            ]
        };
        let conversion = run(with_typo("xi"));
        assert_eq!(conversion.text, "关系");
        assert_eq!(conversion.words[0].syllables, ["guan", "xi"]);
        // 原样 干洗 两个单字的得分远低于 关系 − 4.5：噪声信道选纠正，路径带着代价
        assert_eq!(conversion.penalty, 4.5);
        let conversion = run(with_typo("xie"));
        assert_eq!(conversion.text, "感谢");
        assert_eq!(conversion.penalty, 0.0);
    }
}
