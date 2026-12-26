//! 拼音词级候选的分类重排与首音节单字首页保底。
//!
//! `arrange_chinese` 对应青简 `ranking::arrange`：多音节输入时先按类别分段（词 → 首音节单字 →
//! 其余整词 / 拆读 → 其余单字），拆开音节的读法不再夹在单字中间；本仓库没有 emoji / 次词库标记，
//! 只处理中文词与单字。

use std::collections::HashMap;

use crate::candidate::{Candidate, CandidateKind};

/// 首音节单字之前最多几个词（整词、猜测、前缀词合计）：其余都排到单字后面，
/// 让第一二页就能逐字选（`ceshi` 给 测试 / 侧石 / 侧视 之后就是 测 / 侧 / 册）。
pub(super) const WORDS_BEFORE_SINGLE_CHARS: usize = 6;

/// 单字前已有 [`WORDS_BEFORE_SINGLE_CHARS`] 个词时，完整同音词还能多排到这么多个。
pub(super) const EXACT_WHOLE_WORDS_BEFORE_SINGLE_CHARS: usize = 7;

/// 首音节其余单字之前至多排几个词（含单字前的 6 个），再多的排到全部单字之后。
pub(super) const WORDS_BEFORE_ALL_SINGLE_CHARS: usize = 30;

/// 有整词时拆开音节的读法排在首音节的几个单字之后（一页）。
pub(super) const SINGLE_CHARS_BEFORE_SPLIT: usize = 9;

/// 有整词时拆开音节的读法在首音节其余单字之前至多留几条，其余排到全部单字之后。
pub(super) const SPLIT_READINGS_BEFORE_SINGLES: usize = 3;

/// 无原样整词、也无可靠原样多字前缀的完整全拼输入下，完整读音与整串只差一次编辑的拆读前缀
/// 至多留这么多个在首音节单字之前兜底。
pub(super) const UNWORDED_SPLIT_PREFIX_FALLBACK: usize = 1;

/// 预测补全（以输入为前缀、多出几个没敲的音节的长词）排在前缀词之前的最多条数。
pub(super) const COMPLETIONS_BEFORE_PREFIXES: usize = 3;

/// 首音节的第一个单字最晚排到第几位（从 1 数）：缺省也是最大的一页 9 个。
pub(super) const FIRST_SINGLE_CHAR_BY: usize = 9;

/// 候选的排序元数据（来自 `Scored`），按候选文本对应。
#[derive(Debug, Clone, Copy)]
pub(super) struct WordMeta {
    pub(super) split: bool,
    pub(super) coverage: usize,
    pub(super) exact: bool,
    pub(super) full_last: bool,
    pub(super) tier: u8,
    pub(super) chosen: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SplitProximity {
    Far,
    NearPrefix,
    NearWhole,
}

pub(super) struct ArrangeContext {
    /// 整段输入的字母数。
    pub(super) whole: usize,

    /// 其中完整音节的字母数（末尾没打完的音节不算）。
    pub(super) complete: usize,

    /// 首选切分首音节的字母数。
    pub(super) first: usize,

    /// 输入有一种全是完整音节的切法。
    pub(super) clean: bool,

    /// 首选切分各音节拼起来（不含分隔符）。
    pub(super) typed: String,
}

/// 按类别重排最终列表里的中文候选：只动中文候选所在的位置，整句 / 英文 / 快捷候选保持原位。
pub(super) fn arrange_chinese(
    items: &mut [Candidate],
    meta: &HashMap<String, WordMeta>,
    ctx: &ArrangeContext,
) {
    if ctx.whole <= ctx.first {
        return;
    }
    let positions: Vec<usize> = items
        .iter()
        .enumerate()
        .filter(|(_, candidate)| {
            candidate.kind == CandidateKind::Chinese && meta.contains_key(&candidate.text)
        })
        .map(|(index, _)| index)
        .collect();
    if positions.is_empty() {
        return;
    }
    let mut entries: Vec<(Candidate, WordMeta)> = positions
        .iter()
        .map(|&index| {
            let candidate = items[index].clone();
            let info = meta[&candidate.text];
            (candidate, info)
        })
        .collect();

    let several = ctx.whole > ctx.first;
    let single = |candidate: &Candidate, info: &WordMeta| {
        several && info.coverage <= ctx.first && candidate.text.chars().count() == 1
    };
    let worded = entries
        .iter()
        .any(|(_, info)| !info.split && info.coverage >= ctx.whole);
    let has_clean_prefix = !worded
        && ctx.clean
        && entries.iter().any(|(candidate, info)| {
            !info.split
                && info.coverage < ctx.whole
                && info.coverage > ctx.first
                && candidate.text.chars().count() >= 2
        });
    let mut split_prefix_fallback = if !worded && ctx.clean && !has_clean_prefix {
        UNWORDED_SPLIT_PREFIX_FALLBACK
    } else {
        0
    };
    let split_proximity = |candidate: &Candidate| {
        let reading: String = candidate.syllables.concat();
        let prefix = ctx
            .typed
            .get(..reading.len().min(ctx.typed.len()))
            .unwrap_or(&ctx.typed);
        if edit_distance(&reading, prefix) > 1 {
            SplitProximity::Far
        } else if edit_distance(&reading, &ctx.typed) <= 1 {
            SplitProximity::NearWhole
        } else {
            SplitProximity::NearPrefix
        }
    };
    let exact_homophone = |candidate: &Candidate, info: &WordMeta| {
        !info.split
            && info.tier == 0
            && !candidate.syllables.is_empty()
            && info.coverage >= ctx.whole
            && info.exact
            && info.full_last
    };

    let mut words: Vec<(Candidate, WordMeta, bool)> = Vec::with_capacity(entries.len());
    let mut guesses: Vec<(Candidate, WordMeta, bool)> = Vec::new();
    let mut prefixes: Vec<(Candidate, WordMeta, bool)> = Vec::new();
    let mut singles: Vec<(Candidate, WordMeta)> = Vec::new();
    let mut split: Vec<(Candidate, WordMeta)> = Vec::new();
    for (candidate, info) in entries.drain(..) {
        let is_single = single(&candidate, &info);
        let is_first_single = is_single && info.coverage == ctx.first;
        if is_first_single {
            singles.push((candidate, info));
        } else if info.split && worded && (info.coverage < ctx.whole || !info.chosen) {
            split.push((candidate, info));
        } else if is_single {
            singles.push((candidate, info));
        } else if info.split && ctx.clean && info.coverage < ctx.whole {
            if split_prefix_fallback > 0 && split_proximity(&candidate) == SplitProximity::NearWhole
            {
                split_prefix_fallback -= 1;
                words.push((candidate, info, false));
            } else {
                split.push((candidate, info));
            }
        } else if info.chosen {
            words.push((candidate, info, true));
        } else if info.coverage < ctx.whole && info.coverage < ctx.complete {
            prefixes.push((candidate, info, false));
        } else if info.coverage < ctx.whole {
            words.push((candidate, info, false));
        } else if ctx.clean && (!info.exact || !info.full_last) {
            guesses.push((candidate, info, false));
        } else {
            words.push((candidate, info, false));
        }
    }
    let late = guesses.split_off(guesses.len().min(COMPLETIONS_BEFORE_PREFIXES));
    words.extend(guesses);
    words.extend(prefixes);
    let mut budget = WORDS_BEFORE_SINGLE_CHARS;
    let mut placed = 0usize;
    let (front, rest): (Vec<_>, Vec<_>) = words.into_iter().partition(|entry| {
        let (candidate, info, kept) = entry;
        let fits = *kept
            || budget > 0
            || (placed < EXACT_WHOLE_WORDS_BEFORE_SINGLE_CHARS && exact_homophone(candidate, info));
        if !kept {
            budget = budget.saturating_sub(1);
        }
        placed += usize::from(fits);
        fits
    });
    let (rest_whole, rest): (Vec<_>, Vec<_>) = rest
        .into_iter()
        .partition(|(_, info, _)| info.coverage >= ctx.complete);
    let more_singles = singles.split_off(singles.len().min(SINGLE_CHARS_BEFORE_SPLIT));
    let (mut split, far_split): (Vec<_>, Vec<_>) = split
        .into_iter()
        .partition(|(candidate, _)| split_proximity(candidate) != SplitProximity::Far);
    let more_split = split.split_off(split.len().min(SPLIT_READINGS_BEFORE_SINGLES));
    let room = WORDS_BEFORE_ALL_SINGLE_CHARS.saturating_sub(front.len());
    let mut later: Vec<(Candidate, WordMeta)> = rest_whole
        .into_iter()
        .map(|(candidate, info, _)| (candidate, info))
        .chain(split)
        .chain(
            rest.into_iter()
                .map(|(candidate, info, _)| (candidate, info)),
        )
        .collect();
    let overflow = later.split_off(later.len().min(room));
    let mut ordered: Vec<Candidate> = Vec::with_capacity(items.len());
    ordered.extend(front.into_iter().map(|(candidate, _, _)| candidate));
    ordered.extend(singles.into_iter().map(|(candidate, _)| candidate));
    ordered.extend(later.into_iter().map(|(candidate, _)| candidate));
    ordered.extend(more_singles.into_iter().map(|(candidate, _)| candidate));
    ordered.extend(overflow.into_iter().map(|(candidate, _)| candidate));
    ordered.extend(late.into_iter().map(|(candidate, _, _)| candidate));
    ordered.extend(more_split.into_iter().map(|(candidate, _)| candidate));
    ordered.extend(far_split.into_iter().map(|(candidate, _)| candidate));
    for (slot, candidate) in positions.into_iter().zip(ordered) {
        items[slot] = candidate;
    }
}

/// 输入不止一个音节、首音节的第一个单字排在 [`FIRST_SINGLE_CHAR_BY`] 之后时，把单字前面离它最近的词
/// 挪到单字那一段后面，挪到单字进第一页或前面没有词可挪为止；这个输入下选过的词（`kept`）不动，
/// 整句 / 英文 / 快捷候选不动。
pub(super) fn keep_single_char_on_first_page(
    items: &mut Vec<Candidate>,
    several: bool,
    kept: impl Fn(&Candidate) -> bool,
) {
    if !several {
        return;
    }
    let is_single = |candidate: &Candidate| {
        candidate.kind == CandidateKind::Chinese && candidate.text.chars().count() == 1
    };
    let Some(mut first) = items.iter().position(is_single) else {
        return;
    };
    let mut moved: Vec<Candidate> = Vec::new();
    while first >= FIRST_SINGLE_CHAR_BY {
        let Some(word) = items[..first]
            .iter()
            .rposition(|candidate| candidate.kind == CandidateKind::Chinese && !kept(candidate))
        else {
            break;
        };
        moved.push(items.remove(word));
        first -= 1;
    }
    if moved.is_empty() {
        return;
    }
    let after = first + items[first..].iter().take_while(|c| is_single(c)).count();
    moved.reverse();
    items.splice(after..after, moved);
}

fn edit_distance(left: &str, right: &str) -> usize {
    let left = left.as_bytes();
    let right = right.as_bytes();
    let mut previous: Vec<usize> = (0..=right.len()).collect();
    let mut current = vec![0usize; right.len() + 1];
    for (i, &a) in left.iter().enumerate() {
        current[0] = i + 1;
        for (j, &b) in right.iter().enumerate() {
            let substitution = previous[j] + usize::from(a != b);
            current[j + 1] = substitution.min(previous[j + 1] + 1).min(current[j] + 1);
        }
        std::mem::swap(&mut previous, &mut current);
    }
    previous[right.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(text: &str) -> Candidate {
        Candidate {
            text: text.to_owned(),
            display: None,
            kind: CandidateKind::Chinese,
            syllables: Vec::new(),
            reading: None,
            auxiliary: None,
            auxiliary_typed: None,
            syllable_correction: None,
        }
    }

    #[test]
    fn words_nearest_the_chars_make_room_on_the_first_page() {
        let mut items: Vec<Candidate> = [
            "一一", "二二", "三三", "四四", "五五", "六六", "七七", "八八", "选过", "句",
        ]
        .into_iter()
        .map(candidate)
        .collect();
        keep_single_char_on_first_page(&mut items, true, |c| c.text == "选过");
        let texts: Vec<&str> = items.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts[7..], ["选过", "句", "八八"]);
    }

    #[test]
    fn single_syllable_or_early_char_is_left_alone() {
        let texts: Vec<&str> = [
            "一一", "二二", "三三", "四四", "五五", "六六", "七七", "八八", "九九", "句",
        ]
        .into();
        let mut items: Vec<Candidate> = texts.iter().map(|text| candidate(text)).collect();
        keep_single_char_on_first_page(&mut items, false, |_| false);
        assert_eq!(items.last().map(|c| c.text.as_str()), Some("句"));

        let mut items: Vec<Candidate> = texts[1..].iter().map(|text| candidate(text)).collect();
        keep_single_char_on_first_page(&mut items, true, |_| false);
        assert_eq!(items.last().map(|c| c.text.as_str()), Some("句"));
    }
}
