//! 中英混合组句：`ni'de'dian'nao'cpu'xing'hao'shi'shen'me` → 你的电脑CPU型号是什么。
//!
//! 纯拼音切不动（`cpu` / `github` 不是音节）时，把整段重新切成「拼音音节 + 英文词」：英文词来自
//! 随包 / 个人英文词表，作为词图里的一个 span——本次查询专用一本词库，词的读法就是它自己的字母，
//! 词频按词表里的 Zipf 值（×1000）给，交给整句模型当兜底分。这样汉字与英文由同一个 Viterbi 排，
//! 跨段的上文也是连续的（`电脑 → CPU → 型号`）。
//!
//! 只在纯拼音切分失败或留下尾巴时才走这条路：能整段读成拼音的输入行为完全不变。
//! 英文词要查得到（`github` 在随包表里）；查不到的拼写先不认，交给原来的英文候选 / 补全。

use super::*;
use crate::parser::Syllable;

/// 英文词最短几个字母：两个字母的（`ok` / `id`）太容易撞上简拼。
const MIN_MIXED_ENGLISH_LETTERS: usize = 2;

/// 英文词最长几个字母：再长多半是几段拼在一起。
const MAX_MIXED_ENGLISH_LETTERS: usize = 24;

/// DP 里一个位置是怎么来的。
struct Step {
    /// 上一个位置（字节下标）。
    from: usize,

    /// 这一段在切分里的读法：拼音音节，或英文词的小写字母。
    code: String,

    /// 是英文词（切分里占一个音节位）。
    latin: bool,

    /// 拼音末尾没打完的音节为 `false`。
    complete: bool,

    /// 英文词的（显示写法，词频），派生词库用。
    entry: Option<(String, u32)>,

    /// 到这里的段数，用来挑段数最少的切分。
    tokens: usize,

    /// 这一段是按大写敲的英文词：同样段数时优先于可读成拼音的读法（`Run` 的 `run`）。
    prefer: bool,
}

impl Engine {
    /// 把整段切成「拼音音节 + 英文词」：要求覆盖全部字母、两种都出现。
    /// 返回切分与本次专用的英文词库（给整句词图用）。
    pub(super) fn split_mixed(&self, keys: &str) -> Option<(Segmentation, Dictionary)> {
        if !self.mixture_input {
            return None;
        }
        let lists = self.english_lists();
        if lists.is_empty() {
            return None;
        }
        // `'` 只是分隔符：切分按去掉它的字母串算（上屏消耗仍按原串对齐）。
        // 全键拼音按组句里的原样作用域切（带大写英文字面量）：`nidediannaoRun` 里的 `Run`
        // 才是英文词 `run`，大写位置也用来允许 / 优先英文读法。双键拼音传进来的不是缓冲区，
        // 仍按原按键串，并回缓冲区看 Shift 大写。
        let typed_scope = keys == self.composition.scope();
        let (text, raw_of, upper_flags) = if typed_scope {
            let (letters, upper) = self.composition.typed_letters();
            (letters, Vec::new(), upper)
        } else {
            let mut text = String::with_capacity(keys.len());
            let mut raw_of: Vec<usize> = Vec::with_capacity(keys.len());
            for (index, c) in keys.char_indices() {
                if c == '\'' {
                    continue;
                }
                text.push(c);
                raw_of.push(index);
            }
            (text, raw_of, Vec::new())
        };
        if text.len() < MIN_MIXED_ENGLISH_LETTERS + 1
            || !text.bytes().all(|b| b.is_ascii_lowercase())
        {
            return None;
        }
        let n = text.len();
        let mut best: Vec<Option<Step>> = Vec::with_capacity(n + 1);
        best.resize_with(n + 1, || None);
        best[0] = Some(Step {
            from: 0,
            code: String::new(),
            latin: false,
            complete: true,
            entry: None,
            tokens: 0,
            prefer: false,
        });
        for start in 0..n {
            let Some(tokens) = best[start].as_ref().map(|step| step.tokens) else {
                continue;
            };
            let mut pinyin_edge = false;
            for len in 1..=parser::MAX_SYLLABLE_LEN.min(n - start) {
                let piece = &text[start..start + len];
                if parser::is_syllable(piece) {
                    pinyin_edge = true;
                    improve(
                        &mut best,
                        start + len,
                        Step {
                            from: start,
                            code: piece.to_owned(),
                            latin: false,
                            complete: true,
                            entry: None,
                            tokens: tokens + 1,
                            prefer: false,
                        },
                    );
                } else if start + len == n && parser::is_syllable_prefix(piece) {
                    improve(
                        &mut best,
                        n,
                        Step {
                            from: start,
                            code: piece.to_owned(),
                            latin: false,
                            complete: false,
                            entry: None,
                            tokens: tokens + 1,
                            prefer: false,
                        },
                    );
                }
            }
            for len in MIN_MIXED_ENGLISH_LETTERS..=MAX_MIXED_ENGLISH_LETTERS.min(n - start) {
                let code = &text[start..start + len];
                // 大写敲的英文段（`CPU` / `Run`）不当拼音处理：只要这一段里有大写，
                // 就按英文词认，与「组词」那一侧把大写当英文字面量一致。
                let upper = if typed_scope {
                    upper_flags[start..start + len].iter().any(|upper| *upper)
                } else {
                    self.typed_upper(&raw_of, start, code)
                };
                // 小写敲的：只在这一格压根读不出拼音时认（`cpu` 的 `c`、`github` 的 `g`）。
                // 拼音能读的位置不认——否则 `xinghaode` 里的 `ode` 这类冷门英文词会把
                // `hao de` 切成 `ha` + `ode`（2026-11-15 截图）。
                if !upper && pinyin_edge {
                    continue;
                }
                // 本身就是一个合法拼音音节的英文词（`men` / `an` / `bei`）不在这里认：
                // 拼音读法更自然，认了会让正常拼音输入凭空多出一条混合整句（回放里掉 3 个点）。
                // 按大写敲的例外：`Run` 整段明确是英文，与拼音读法同段数时也要优先。
                if !upper && parser::is_syllable(code) {
                    continue;
                }
                let Some((word, frequency)) = lists.iter().find_map(|list| {
                    let word = list.get(code)?;
                    Some((word.to_owned(), list.frequency(code)?))
                }) else {
                    continue;
                };
                improve(
                    &mut best,
                    start + len,
                    Step {
                        from: start,
                        code: code.to_owned(),
                        latin: true,
                        complete: true,
                        entry: Some((word, frequency)),
                        tokens: tokens + 1,
                        prefer: upper,
                    },
                );
            }
        }
        best[n].as_ref()?;
        // 回溯：全英文 / 全拼音都不算混合，那是别的路径的地盘。
        let mut steps = Vec::new();
        let mut cursor = n;
        while cursor > 0 {
            let step = best[cursor].as_ref()?;
            steps.push((
                step.latin,
                step.code.clone(),
                step.complete,
                step.entry.clone(),
                step.from,
            ));
            if step.from >= cursor {
                return None;
            }
            cursor = step.from;
        }
        steps.reverse();
        let latin = steps.iter().filter(|(latin, ..)| *latin).count();
        if latin == 0 || latin == steps.len() || steps.len() < 2 {
            return None;
        }
        let mut syllables = Vec::with_capacity(steps.len());
        let mut source = String::new();
        for (is_latin, code, complete, entry, from) in steps {
            if is_latin {
                let (word, frequency) = entry?;
                // 按敲的大写就保留大写（`CPU` / `Run` / `GitHub`），不跟反引号轮换；
                // 小写敲的才按 `english_case` 走。读法（`code`）始终小写匹配。
                let mut word = if !typed_scope && self.typed_upper(&raw_of, from, &code) {
                    code.to_ascii_uppercase()
                } else {
                    self.english_case().apply(&word)
                };
                if typed_scope {
                    let mut chars: Vec<char> = word.chars().collect();
                    for (index, upper) in upper_flags[from..from + code.len()].iter().enumerate() {
                        if *upper
                            && let Some(character) = chars.get_mut(index)
                            && character.is_ascii_lowercase()
                        {
                            *character = character.to_ascii_uppercase();
                        }
                    }
                    word = chars.into_iter().collect();
                }
                // 英文词的读法键用大写：本次专用词库按这个大小写键查词，主词库的拼音键
                // 都是小写，同音汉字（`run` 的 润）不会跟英文词争这个音节。
                let key = code.to_ascii_uppercase();
                source.push_str(&format!("{word}\t{key}\t{frequency}\n"));
                syllables.push(Syllable::complete(&key));
            } else if complete {
                syllables.push(Syllable::complete(&code));
            } else {
                syllables.push(Syllable::partial(&code));
            }
        }
        let dictionary = Dictionary::parse(&source).ok()?;
        Some((Segmentation { syllables }, dictionary))
    }

    /// 这一段英文词是不是整段按 Shift 敲的（大写）：是就不跟反引号轮换。
    fn typed_upper(&self, raw_of: &[usize], from: usize, code: &str) -> bool {
        let Some(&start) = raw_of.get(from) else {
            return false;
        };
        let Some(&last) = raw_of.get(from + code.len().saturating_sub(1)) else {
            return false;
        };
        self.composition.is_shifted_span(start, last + 1)
    }

    /// 中英混合的整句候选：整段一个 Viterbi，英文词与汉字一起排。
    /// 交给 [Self::query_reading] 插进候选池（词级候选照常保留），不单独成一次查询。
    /// 返回（候选、权重、路径分）：路径分给调用方跟拼音读法比。
    ///
    /// `anchor` 是拼音读法「出问题的那一格」在去掉分隔符后的字节偏移（中间没打完的音节、
    /// 或切不动留下的尾巴起点）：只有英文词正好盖住这里，混合读法才算把这处异常解释掉了；
    /// 别处的英文词（`me` / `an` 这类也拼得出来的）不足以推翻一个正常的拼音读法。
    pub(super) fn mixed_candidate(
        &self,
        keys: &str,
        anchor: Option<(usize, Option<usize>)>,
    ) -> Option<(Candidate, f64, f64)> {
        let (segmentation, dictionary) = self.split_mixed(keys)?;
        let typed_scope = keys == self.composition.scope();
        let typed_upper = typed_scope.then(|| self.composition.typed_letters().1);
        if let Some((anchor, partial)) = anchor {
            // 中间没打完的音节只有一个字母时才算「这段压根不是拼音」（`c` + `pu` 的 `cpu`）；
            // 更长的残缺音节多半是敲错的拼音，交给纠错那一路，别让英文读法抢。
            if partial.is_some_and(|len| len != 1) {
                return None;
            }
            let anchor = if typed_scope {
                self.composition.typed_letter_offset(anchor)
            } else {
                anchor
            };
            let covered = segmentation
                .syllables
                .iter()
                .scan(0usize, |offset, syllable| {
                    let start = *offset;
                    *offset += syllable.text.len();
                    Some((start, syllable.text.as_str()))
                })
                .any(|(start, text)| {
                    if !(start <= anchor && anchor < start + text.len()) {
                        return false;
                    }
                    let upper = typed_upper.as_ref().is_some_and(|flags| {
                        flags
                            .get(start..start + text.len())
                            .is_some_and(|span| span.iter().any(|upper| *upper))
                    });
                    upper
                        || (text.len() >= 3
                            && !parser::is_syllable(text)
                            && !parser::is_fully_segmentable(text))
                });
            if !covered {
                return None;
            }
        }
        let patterns = segmentation.patterns();
        let conversions = self.sentence_paths_with(&patterns, false, 1, Some(&dictionary));
        let conversion = conversions.into_iter().next()?;
        if conversion.has_placeholder() || conversion.words.len() < 2 {
            return None;
        }
        let weight = conversion.weight();
        let score = conversion.score;
        let syllables = conversion
            .syllables
            .into_iter()
            .map(|syllable| syllable.to_ascii_lowercase())
            .collect();
        Some((
            Candidate {
                text: conversion.text,
                display: None,
                kind: CandidateKind::Sentence,
                syllables,
                reading: None,
                auxiliary: None,
                auxiliary_typed: None,
                syllable_correction: None,
            },
            weight,
            score,
        ))
    }
}

/// 段数更少才收：少一段意味着多一个更长的词，切分更像话；
/// 同样段数时按大写敲的英文词可以压过可读成拼音的读法（`Run` 的 `run`）。
fn improve(best: &mut [Option<Step>], to: usize, step: Step) {
    let better = match best[to].as_ref() {
        None => true,
        Some(existing) => {
            step.tokens < existing.tokens
                || (step.tokens == existing.tokens && step.prefer && !existing.prefer)
        }
    };
    if better {
        best[to] = Some(step);
    }
}
