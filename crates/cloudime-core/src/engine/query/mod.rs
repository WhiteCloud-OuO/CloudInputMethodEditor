//! 候选生成：按模式分派查询，整句转换与词级查找，位置展开。

use super::*;

mod arrange;
mod boundary;
mod english_tail;
mod mixed;
mod name;
mod reading;
mod result;

use reading::CANDIDATE_READING_LIMIT;
mod snapshot;
mod spelling;

/// 一两个字母的输入会命中十几万个词（`z` 有 17 万），全收下来再评分会把按键预算吃光。
/// 每个音节键只取词频最高的前几条，足够排出前 500 条候选。
const SHORT_PREFIX_PER_KEY: usize = 128;

/// 形码「英文混输」最多追加几条英文候选（精确词 + 前缀补全）。
const SHAPE_ENGLISH_CANDIDATES: usize = 9;

pub(crate) use english_tail::EnglishTail;
pub use result::Query;
pub(super) use result::join_marked;
pub(super) use result::join_marked_typed;
pub(super) use snapshot::QuerySnapshot;

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

/// 简体转换器：把词库里混进来的繁体异体收敛成简体。全局只建一次（建表有成本），
/// 简繁两种模式都先用它归一，再按需走 S2T；这样词库里的「册 / 冊」不会重复出现。
fn simplified_converter() -> Option<&'static ferrous_opencc::OpenCC> {
    static CONVERTER: OnceLock<Option<ferrous_opencc::OpenCC>> = OnceLock::new();
    CONVERTER
        .get_or_init(|| {
            match ferrous_opencc::OpenCC::from_config(ferrous_opencc::config::BuiltinConfig::T2s) {
                Ok(converter) => Some(converter),
                Err(error) => {
                    tracing::warn!(%error, "简体转换器初始化失败，候选可能混入繁体");
                    None
                }
            }
        })
        .as_ref()
}

/// 启动时预热简体转换器，别让第一次查询等建表。
pub(super) fn warm_simplified() {
    let _ = simplified_converter();
}

/// 候选右侧要显示的辅助码：`related` 是**光标前那个音节**在候选里的字下标，取那个字的码。
/// 单字表里没有（表里只有整词码）时按「一格一位」切开取那一位 —— 与 [`crate::shuangpin::keeps`]
/// 的「先找词」一致。表里没有就是 `None`（角标位置空着）。
///
/// 返回 `(完整码, 已经敲上的那几位)`：`typed` 是这个词每个字敲的辅助码（与 `keeps` 同一份），
/// 已经敲上的那几位填进 `Candidate::auxiliary_typed`，候选窗口画下划线用。
fn candidate_auxiliary(
    candidate: &Candidate,
    related: usize,
    typed: &[String],
    codes: &dyn crate::shuangpin::AuxiliaryTable,
) -> Option<(String, Option<String>)> {
    let chars: Vec<char> = candidate.display_text().chars().collect();
    // 候选比那个位置短（`开` 配两个音节）：这个位置上没有字，不显示
    if related >= chars.len() {
        return None;
    }
    let code = chars
        .get(related)
        .and_then(|character| codes.codes(&character.to_string()))
        .and_then(|codes| codes.first())
        .cloned()
        .or_else(|| {
            // 表里只有整词码：按「一格一位」切开取那一位
            let letters: Vec<char> = codes
                .codes(candidate.display_text())?
                .first()?
                .chars()
                .collect();
            (letters.len() == chars.len()).then(|| letters[related].to_string())
        })?;
    // 那个字敲了几位：空串 / 没这一项就是一位都没敲（不画下划线）
    let typed = typed
        .get(related)
        .filter(|typed| !typed.is_empty())
        .cloned();
    Some((code, typed))
}

/// 辅助码筛选：候选整体当一个**词**（先找词），没词再按字查（见 [`crate::shuangpin::keeps`]）——
/// **逐字对应**：候选的字跟敲的辅助码按顺序对齐（候选总是从这一串的开头算）。
fn keeps_candidate(
    candidate: &Candidate,
    typed: &[String],
    table: &dyn crate::shuangpin::AuxiliaryTable,
) -> bool {
    let chars = candidate.text.chars().count();
    let codes: Vec<String> = typed[..chars.min(typed.len())].to_vec();
    crate::shuangpin::keeps(&[(candidate.text.clone(), codes)], table)
}

/// 一段**给定**的读法：双键拼音把方案解出的音节直接交进来，[`Engine::query_reading`] 不再自己切。
struct Reading {
    /// 这一段按键的几种切法。同一个位置有几种可能时（尾巴上那半个音节）就列几份，候选按**并集**出。
    segmentations: Vec<Segmentation>,

    /// 与 `segmentations` 一一对应的按键跨度：`spans[i][n]` = 第 i 种切分前 n 个音节占几个键。
    /// 混合简拼下每个音节占 1 键或 2 键，不能按音节数乘二推。
    spans: Vec<Vec<usize>>,

    /// 参与断句的按键总数（不含 `'`，含辅助码），用来识别覆盖不全的残码读法。
    key_count: usize,
}

/// V 模式里 `@` 后面的省份拼音 + 字母；不是 `v@...` 就 `None`。
fn plate_query(scope: &str) -> Option<&str> {
    scope
        .strip_prefix(shortcut::EXPRESSION_PREFIX)?
        .strip_prefix('@')
}

/// V 模式里 `#` 后面的姓名拼音；不是 `v#...` 就 `None`。
fn name_query(scope: &str) -> Option<&str> {
    scope
        .strip_prefix(shortcut::EXPRESSION_PREFIX)?
        .strip_prefix('#')
}

/// 形码方案里时间类快捷候选：用「时间 / 日期 / 星期 / 现在」在码表里的全码映射，
/// 不再认拼音的 `rq` / `sj` / `xq` / `xz`。启用 `z` 模式时 body 里的 `z` 当通配一位，开头是 z 直接吞键。
fn shape_time_kind(table: &crate::shape::Table, body: &str) -> Option<shortcut::TimeShortcut> {
    if body.is_empty() || (table.z_modes() && body.starts_with('z')) {
        return None;
    }
    let mut hit = None;
    for (word, kind) in [
        ("时间", shortcut::TimeShortcut::Time),
        ("日期", shortcut::TimeShortcut::Date),
        ("星期", shortcut::TimeShortcut::Weekday),
        ("现在", shortcut::TimeShortcut::Now),
    ] {
        let Some(code) = table.code_of(word) else {
            continue;
        };
        if !shape_code_matches(table, body, code) {
            continue;
        }
        // 一个通配模式同时命中多个词时不猜，交给运算 / 中文数字分支。
        if hit.is_some() {
            return None;
        }
        hit = Some(kind);
    }
    hit
}

/// 形码 V 模式里的编码：启用 `z` 模式时开头不能是 z（吞键），中间 / 末尾的 z 当通配一位（`*`）。
fn shape_v_pattern(table: &crate::shape::Table, code: &str) -> Option<String> {
    if code.is_empty() || (table.z_modes() && code.starts_with('z')) {
        return None;
    }
    Some(if table.wildcard() {
        code.replace('z', "*")
    } else {
        code.to_owned()
    })
}

/// 形码通配：启用通配时 `z`（或内部转成的 `*`）对任意一位字符；否则按原样比。
fn shape_code_matches(table: &crate::shape::Table, pattern: &str, code: &str) -> bool {
    pattern.len() == code.len()
        && pattern.bytes().zip(code.bytes()).all(|(pattern, code)| {
            pattern == code || (table.wildcard() && (pattern == b'z' || pattern == b'*'))
        })
}

/// 输入是否全是笔画字符（`aeiou`）。
fn is_stroke_input(keys: &str) -> bool {
    !keys.is_empty()
        && keys
            .chars()
            .all(|c| matches!(c, 'a' | 'e' | 'i' | 'o' | 'u'))
}

/// 声笔的声母键。
fn is_shengmu(c: char) -> bool {
    "bpmfdtnlgkhjqxzcsrywv".contains(c)
}

/// 能当提示显示的码：`声母 + 小写字母 / 标点`（缩减码、声声词）。
/// 数选码含数字，留给「数选提示候选」，这里不显示。
/// 形码候选的剩余编码：完整编码去掉已敲前缀，只在「设置开着、没有通配符、确实还有剩」时返回。
fn remaining_shape_code(code: &str, keys: &str, wildcard: bool) -> Option<String> {
    (code.len() > keys.len() && code.starts_with(keys) && !wildcard)
        .then(|| code[keys.len()..].to_owned())
}

fn is_hint_code(code: &str) -> bool {
    let mut chars = code.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !is_shengmu(first) {
        return false;
    }
    let Some(second) = chars.next() else {
        return false;
    };
    second.is_ascii_lowercase()
        && chars.all(|c| c.is_ascii_lowercase() || matches!(c, ';' | '\'' | ',' | '.' | '/'))
}

/// 候选右侧的提示码：同一个字词在词典里的其它编码，取长度不超过当前输入、格式像
/// 缩减码 / 声声词的，最多三条。输入已经等于某条码时它不算提示。
fn shape_hint_text(hints: &crate::shape::HintTable, text: &str, input: &str) -> Option<String> {
    let mut codes: Vec<&str> = hints
        .codes(text)
        .iter()
        .map(|code| code.as_ref())
        .filter(|code| *code != input && code.len() <= input.len() && is_hint_code(code))
        .collect();
    codes.sort_by_key(|code| (code.len(), *code));
    codes.dedup();
    (!codes.is_empty()).then(|| codes.iter().take(3).copied().collect::<Vec<_>>().join(" "))
}

/// 去掉最后一个字（提示候选把词末字换成声笔字）。
fn strip_last_char(text: &str) -> &str {
    text.char_indices()
        .next_back()
        .map_or("", |(index, _)| &text[..index])
}

/// 码表里编码正好是 `code` 的最高权重条目的文字。
fn shape_exact_text(table: &crate::shape::Table, code: &str) -> Option<String> {
    table
        .exact(code)
        .first()
        .map(|entry| entry.text.to_string())
}

/// 一个提示候选：`reading` 是选择键，壳按它直接选中；`syllables` 是整段输入，上屏吃掉整段。
fn shape_prompt_candidate(text: String, key: char, keys: &str) -> Candidate {
    Candidate {
        text,
        display: None,
        kind: CandidateKind::Chinese,
        syllables: vec![keys.to_owned()],
        reading: Some(key.to_string()),
        auxiliary: None,
        auxiliary_typed: None,
        syllable_correction: None,
    }
}

impl Engine {
    /// 把候选统一成简体，并去掉转换后重复的条目：保留排名靠前的那条（候选已排好序），
    /// 同时把 `weights` 的键跟着改过去（多个异体合并时取较大的权重）。
    fn simplify_candidates(&self, query: &mut Query) {
        let Some(converter) = simplified_converter() else {
            return;
        };
        let mut seen = HashSet::new();
        let mut converted = HashSet::new();
        let mut items = Vec::with_capacity(query.candidates.items.len());
        for mut candidate in std::mem::take(&mut query.candidates.items) {
            let original = candidate.text.clone();
            let simplified = converter.convert(&original);
            let changed = simplified != original;
            if changed {
                candidate.text.clone_from(&simplified);
            }
            if let Some(display) = candidate.display.as_mut() {
                *display = converter.convert(display);
            }
            if let Some(weight) = query.weights.remove(&original) {
                query
                    .weights
                    .entry(simplified.clone())
                    .and_modify(|current| *current = current.max(weight))
                    .or_insert(weight);
            }
            let duplicate = !seen.insert(simplified.clone());
            if changed {
                converted.insert(simplified.clone());
            }
            let keep_all = self
                .shape
                .as_ref()
                .is_some_and(crate::shape::Table::cangjie);
            if !keep_all && duplicate && (changed || converted.contains(&simplified)) {
                continue;
            }
            items.push(candidate);
        }
        query.candidates.items = items;
    }

    /// `v@...` 的车牌候选：`@sua` → `苏A` / `江苏省南京市` / `江苏南京`。
    /// 只按 key 前缀匹配；同一 key 有多个省份时全都列出。
    fn plate_candidates(&self, query: &str) -> Vec<Candidate> {
        if let Some(table) = &self.shuangpin {
            return self.shuangpin_plate_candidates(table, query);
        }
        if self.shape.is_some() {
            return self.shape_plate_candidates(query);
        }
        let Some(plates) = &self.plates else {
            return Vec::new();
        };
        let normalized: String = query
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .map(|ch| ch.to_ascii_lowercase())
            .collect();
        if normalized.is_empty() {
            return Vec::new();
        }
        let mut seen = HashSet::new();
        let mut items = Vec::new();
        for entry in plates.prefix(&normalized, 12) {
            for text in [entry.plate, entry.full, entry.short] {
                if text.is_empty() {
                    continue;
                }
                if seen.insert(text.to_owned()) {
                    items.push(Candidate {
                        text: text.to_owned(),
                        display: None,
                        kind: CandidateKind::Shortcut,
                        syllables: Vec::new(),
                        reading: None,
                        auxiliary: None,
                        auxiliary_typed: None,
                        syllable_correction: None,
                    });
                }
            }
        }
        items
    }

    /// 形码 `v@`：`iynt'c` → 沪C。`'` 前是省份字的五笔编码，`'` 后是车牌字母；
    /// 还没敲 `'` 时把整段当地址编码，列出这些省份字对应的全部车牌。
    fn shape_plate_candidates(&self, query: &str) -> Vec<Candidate> {
        let (Some(plates), Some(table)) = (&self.plates, &self.shape) else {
            return Vec::new();
        };
        let (code, letter) = match query.split_once('\'') {
            Some((code, rest)) => (code, rest.chars().find(char::is_ascii_alphanumeric)),
            None => (query, None),
        };
        let Some(pattern) = shape_v_pattern(table, code) else {
            return Vec::new();
        };
        let provinces: Vec<char> = table
            .candidates(&pattern, 200)
            .into_iter()
            .filter(|entry| entry.text.chars().count() == 1)
            .filter_map(|entry| entry.text.chars().next())
            .collect();
        if provinces.is_empty() {
            return Vec::new();
        }
        let mut seen = HashSet::new();
        let mut items = Vec::new();
        let mut matched = 0;
        for index in 0..plates.len() {
            let Some(entry) = plates.get(index) else {
                continue;
            };
            let mut chars = entry.plate.chars();
            let Some(province) = chars.next() else {
                continue;
            };
            if !provinces.contains(&province) {
                continue;
            }
            if let Some(letter) = letter {
                let Some(plate_letter) = chars.next() else {
                    continue;
                };
                if !plate_letter.eq_ignore_ascii_case(&letter) {
                    continue;
                }
            }
            matched += 1;
            for text in [entry.plate, entry.full, entry.short] {
                if text.is_empty() || !seen.insert(text.to_owned()) {
                    continue;
                }
                items.push(Candidate {
                    text: text.to_owned(),
                    display: None,
                    kind: CandidateKind::Shortcut,
                    syllables: Vec::new(),
                    reading: None,
                    auxiliary: None,
                    auxiliary_typed: None,
                    syllable_correction: None,
                });
            }
            if matched >= 12 {
                break;
            }
        }
        items
    }

    /// 双拼 `v@`：`huc` → 沪C。按键按当前双拼方案解成省份拼音，最后剩下的一位按键当车牌字母；
    /// 中间不用手动加 `'`。
    fn shuangpin_plate_candidates(
        &self,
        table: &crate::shuangpin::Table,
        query: &str,
    ) -> Vec<Candidate> {
        let Some(plates) = &self.plates else {
            return Vec::new();
        };
        let mut seen = HashSet::new();
        let mut items = Vec::new();
        let mut matched = 0;
        for expansion in table.expand(query) {
            let mut pinyin = String::new();
            for syllable in &expansion.syllables {
                pinyin.push_str(&syllable.pinyin);
            }
            if pinyin.is_empty() {
                continue;
            }
            let trailing: Vec<char> = expansion.trailing.chars().collect();
            let key = match trailing.as_slice() {
                [letter] if letter.is_ascii_alphabetic() => {
                    format!("{pinyin}{}", letter.to_ascii_lowercase())
                }
                _ => pinyin,
            };
            for entry in plates.prefix(&key, 12) {
                matched += 1;
                for text in [entry.plate, entry.full, entry.short] {
                    if text.is_empty() || !seen.insert(text.to_owned()) {
                        continue;
                    }
                    items.push(Candidate {
                        text: text.to_owned(),
                        display: None,
                        kind: CandidateKind::Shortcut,
                        syllables: Vec::new(),
                        reading: None,
                        auxiliary: None,
                        auxiliary_typed: None,
                        syllable_correction: None,
                    });
                }
                if matched >= 12 {
                    break;
                }
            }
            if matched >= 12 {
                break;
            }
        }
        items
    }

    /// 解析当前缓冲区并生成排好序的候选。**不带译文**，译文由 [`Self::annotate`] 补。
    ///
    /// 光标停在拼音中间时只按光标前的那段算候选（`ni|hao` 出 你），光标后的拼音留着，
    /// 选上之后接着组句；见 [`Composition::scope`]。
    pub fn query(&self) -> Result<Query, ParseError> {
        self.last_rescored.set(false);
        self.forget_stale_compose();
        let mut query = match self.query_inner() {
            Ok(query) => query,
            Err(error) => {
                // 切不出来的串：只有正好命中某条短语的输入码时才保留（五笔里还包括长码缩写），
                // 让短语候选照常出来；否则按解析失败把原样输入交回壳。
                if !self
                    .custom_phrases
                    .iter()
                    .any(|phrase| self.phrase_matches(phrase))
                {
                    return Err(error);
                }
                Query::custom_only(
                    &self.composition.typed_text(),
                    self.composition.display_cursor(),
                    self.composition.scope(),
                    self.marked_rest(self.composition.rest()),
                )
            }
        };
        // 已选文本显示在未选拼音之前；候选与光标只对未选拼音算。
        query.selected = self.composition.selected_text();
        // 五笔也出短语：完整输入码直接命中，超过 4 个字母的长码还可以只敲「前 3 + 最后一个字母」。
        self.insert_custom_phrases(&mut query.candidates.items);
        // 逐字输入模式：只留当前（第一个）音节的单字候选，选完一个字后剩余的拼音留给下一次查询。
        if self.character_input {
            let first = query
                .segmentations
                .first()
                .and_then(|segmentation| segmentation.syllables.first())
                .map(|syllable| (syllable.text.clone(), syllable.complete));
            keep_single_characters(
                &mut query.candidates.items,
                first
                    .as_ref()
                    .map(|(text, complete)| (text.as_str(), *complete)),
            );
        }
        // 选词模型重排完按音节长度截断整句展示上限，别把第一页的词挤走。
        let syllables = query
            .segmentations
            .first()
            .map_or(0, |segmentation| segmentation.syllables.len());
        trim_sentence_alternates(&mut query.candidates.items, syllables);
        // 整句截完、选词模型重排完才数得准第一页上排了什么：首音节单字至少有一个留在第一页。
        // 辅码筛选态顺序按码的匹配程度排过，不再挪；只有拼音输入有切分。
        let aux_filtered = self.auxiliary_codes.is_some()
            && self.shuangpin.as_ref().is_some_and(|table| table.auxiliary);
        let several = !aux_filtered
            && !self.english_mode
            && query
                .segmentations
                .first()
                .is_some_and(|segmentation| segmentation.syllables.len() > 1);
        if several {
            let letters = if self.shuangpin.is_some() {
                query
                    .segmentations
                    .first()
                    .map(choice_keys_for_segmentation)
                    .unwrap_or_default()
            } else {
                self.default_choice_keys()
            };
            arrange::keep_single_char_on_first_page(
                &mut query.candidates.items,
                true,
                |candidate| {
                    let reading = crate::engine::reading_choice_key(&candidate.syllables);
                    letters
                        .char_indices()
                        .map(|(at, character)| at + character.len_utf8())
                        .any(|end| {
                            self.choice_weight_with_reading(
                                &letters[..end],
                                &candidate.text,
                                reading.as_deref(),
                            ) > 0
                        })
                },
            );
        }
        // 词库里同时有简繁异体（`册` / `冊`）：先统一成简体并去重，繁体模式后面再整体转回去。
        // 仓颉繁体模式例外：码表里本来就有简繁两套字形，先归一成简体再转回会丢掉「髮 / 發」这类区别，
        // 所以保留原字形，只把简体候选转成繁体。
        let cangjie_shape = self
            .shape
            .as_ref()
            .is_some_and(crate::shape::Table::cangjie);
        if !(self.traditional && cangjie_shape) {
            self.simplify_candidates(&mut query);
        }
        // 给输入日志留个摘要：上屏时才知道选了什么，这里才知道看到了什么
        let pinyin = match &query.correction {
            Some(correction) => correction.segmentation.joined("'"),
            None => join_marked(&query.segmentations, &query.tail),
        };
        *self.last_query.borrow_mut() = Some(QuerySnapshot {
            scope: self.composition.scope().to_owned(),
            pinyin,
            corrected: query.correction.is_some(),
            candidates: query
                .candidates
                .items
                .iter()
                .take(QuerySnapshot::MAX_CANDIDATES)
                .map(|c| c.text.clone())
                .collect(),
            rescored: self.last_rescored.get(),
        });

        if self.traditional
            && let Some(opencc) = &self.opencc
        {
            for candidate in &mut query.candidates.items {
                if !matches!(
                    candidate.kind,
                    CandidateKind::Chinese | CandidateKind::Sentence
                ) {
                    continue;
                }
                if cangjie_shape {
                    let original = candidate.text.clone();
                    let simplified = simplified_converter().map_or_else(
                        || original.clone(),
                        |converter| converter.convert(&original),
                    );
                    if simplified != original {
                        // 候选本来就是繁体（如 髮）：保留原字形，不把它映射成简体再转回来，
                        // 上屏后的自动造词也按原字形算码、记住原字形。
                    } else {
                        // 候选是简体或共用字形：转成繁体显示。
                        let traditional_text = opencc.convert(&original);
                        if traditional_text != original {
                            self.traditional_map
                                .borrow_mut()
                                .insert(traditional_text.clone(), original);
                            candidate.text = traditional_text;
                        }
                    }
                    continue;
                }
                let traditional_text = opencc.convert(&candidate.text);
                self.traditional_map
                    .borrow_mut()
                    .insert(traditional_text.clone(), candidate.text.clone());
                candidate.text = traditional_text;
            }
        }
        // 仓颉 z 模式的临时拼音候选经过简繁转换后文字会变：反查码按最终显示的文字重查一遍
        // （五笔码表没有繁体码，沿用转换前的反查码）。
        if self.shape_z_mode()
            && let Some(table) = self.shape.as_ref().filter(|table| table.cangjie())
        {
            for candidate in &mut query.candidates.items {
                if matches!(
                    candidate.kind,
                    CandidateKind::Chinese | CandidateKind::Sentence
                ) {
                    candidate.auxiliary = table.code_of(&candidate.text).map(str::to_owned);
                    candidate.auxiliary_typed = None;
                }
            }
        }
        // 所有候选匹配、结构排序都做完后再换显示切分：只影响拼音行里 `'` 的位置。
        if let Some(display) = query.display_segmentations.take() {
            query.segmentations = display;
        }

        Ok(query)
    }

    /// 只按英文词表的前缀匹配当前缓冲区（i 模式输入多个字母时用）。
    ///
    /// 与英文模式同一条匹配路径；不写入 `last_query`，因为它不是一次完整的拼音查询。
    pub fn query_english_words(&self) -> Query {
        let keys = self.composition.scope().to_owned();
        let rest = self.marked_rest(self.composition.rest());
        self.query_english(&keys, rest, Instant::now())
    }

    pub(super) fn query_inner(&self) -> Result<Query, ParseError> {
        let start = Instant::now();
        *self.shape_keys.borrow_mut() = None;
        let keys = self.composition.scope();
        let rest = self.marked_rest(self.composition.rest());
        if self.english_mode {
            return Ok(self.query_english(keys, rest, start));
        }
        // 双键拼音：先按方案的键位表把按键还原成完整拼音，再走后面的拼音查询。
        // 同键多义（`t` = ve/ue）会有几种解法，逐个试、取第一个能出候选的 —— 非法那一支自然落选。
        // 放在 `is_raw` **之前**：双拼的按键（含大写辅助码）就是这套方案的输入，别被「直通段」截走；
        // 也放在表达式 **之前**：`v` / `u` / `i` 那三种面板（表达式、区位、符号）仅全键拼音可用。
        // 喂给解码器的是**大小写原样**的那一份（`typed_scope`）：大写字母进缓冲区时被压成小写
        // 只记了 shifted 标记，辅助码全靠大小写区分。
        if !self.forced_expression
            && !self.panel_mode
            && let Some(table) = &self.shuangpin
        {
            return self.query_shuangpin(table, &self.composition.typed_scope(), &rest, start);
        }
        // 形码输入：按键就是编码本身，按前缀查码表；不进拼音切分，也没有 v / u / i 那三种面板。
        // u 模式例外：`u` 在形码里是字根键，这一串要按拼音查。
        if !self.forced_expression
            && !self.panel_mode
            && self.shape_strokes.is_some()
            && is_stroke_input(keys)
        {
            if keys.starts_with('a')
                && keys.len() > 1
                && self.shape_reverse.is_some()
                && let Ok(query) = self.query_shape_reverse(&keys[1..], rest.clone(), start)
            {
                return Ok(query);
            }
            return self.query_shape_strokes(keys, rest, start);
        }
        if !self.forced_expression
            && !self.panel_mode
            && self.shape_reverse.is_some()
            && let Some(body) = keys.strip_prefix('a')
            && !body.is_empty()
        {
            return self.query_shape_reverse(body, rest, start);
        }
        if !self.forced_expression
            && !self.panel_mode
            && let Some(table) = &self.shape
        {
            return self.query_shape(table, keys, &self.composition.typed_scope());
        }
        if keys.starts_with(EXPRESSION_PREFIX) {
            return Ok(self.query_expression(keys, rest, start));
        }
        if is_raw(keys) {
            return Ok(self.query_raw(keys, rest, start));
        }
        self.query_phonetic(keys, rest, start, true)
    }

    /// 形码查询。两种分支：
    ///
    /// - **z 模式**（作用域以 `z` 开头）：`z` 后面的字母交给拼音引擎（软件默认词库 / 用户词库 /
    ///   第三方词库），再给每条中文候选标上它当前方案的完整码（五笔 `云朵 [fcms]`；仓颉标准 / 速成码）；
    /// - **纯形码**：已经敲的整串当编码（启用通配时中间 / 末尾的 `z` 是通配一位，显示成 `*`），
    ///   命中码表里符合的条目。单键先放一级简码（`一 [①]`），英文混输开着时再在中文候选后面追加英文词。
    ///
    /// 拼音行里的 `z` 通配显示成 `*`（`fc*s`）；一个候选都没有时返回
    /// [`ParseError::NoSegmentation`]，壳按「切不动的串」原样画预编辑。
    /// 声笔笔画反查：`uuao` 这样的笔画串走 `strokes` 前缀表，给候选标声笔码与部首。
    fn query_shape_strokes(
        &self,
        keys: &str,
        rest: String,
        start: Instant,
    ) -> Result<Query, ParseError> {
        let strokes = self
            .shape_strokes
            .as_ref()
            .ok_or(ParseError::NoSegmentation)?;
        let entries = strokes.candidates(keys, crate::shape::MAX_CANDIDATES);
        if entries.is_empty() {
            return Err(ParseError::NoSegmentation);
        }
        let mut items = Vec::with_capacity(entries.len());
        let mut weights = HashMap::with_capacity(entries.len());
        for entry in entries {
            weights
                .entry(entry.text.to_string())
                .or_insert(f64::from(entry.weight));
            let reading = self.shape_reverse.as_ref().and_then(|reverse| {
                reverse
                    .get(&entry.text)
                    .map(|reverse_entry| match &reverse_entry.radical {
                        Some(radical) => format!("{} [{}]", reverse_entry.code, radical),
                        None => reverse_entry.code.to_string(),
                    })
            });
            items.push(Candidate {
                text: entry.text.to_string(),
                display: None,
                kind: CandidateKind::Chinese,
                syllables: vec![entry.code.to_string()],
                reading,
                auxiliary: None,
                auxiliary_typed: None,
                syllable_correction: None,
            });
        }
        Ok(Query {
            segmentations: Vec::new(),
            display_segmentations: None,
            candidates: CandidateList { items },
            weights,
            tail: keys.to_owned(),
            text: keys.to_owned(),
            cursor: keys.chars().count(),
            rest,
            typed_display: Some(keys.to_owned()),
            expanded_pinyin: false,
            selected: String::new(),
            correction: None,
            display_correction: None,
            timings: Timings {
                parse: Duration::ZERO,
                lookup: Duration::ZERO,
                rank: start.elapsed(),
            },
        })
    }

    /// 声笔 `a` 拼音反查：`afang` 按 `fang` 走普通拼音查询，给中文候选标注声笔码与部首。
    fn query_shape_reverse(
        &self,
        body: &str,
        rest: String,
        start: Instant,
    ) -> Result<Query, ParseError> {
        let mut query = self.query_reading(body, None, rest, start, false, false)?;
        let Some(reverse) = self.shape_reverse.as_ref() else {
            return Err(ParseError::NoSegmentation);
        };
        query.candidates.items.retain(|candidate| {
            matches!(
                candidate.kind,
                CandidateKind::Chinese | CandidateKind::Sentence
            )
        });
        for candidate in &mut query.candidates.items {
            if let Some(entry) = reverse.get(&candidate.text) {
                candidate.reading = Some(match &entry.radical {
                    Some(radical) => format!("{} [{}]", entry.code, radical),
                    None => entry.code.to_string(),
                });
            }
        }
        if query.candidates.items.is_empty() {
            return Err(ParseError::NoSegmentation);
        }
        query.text = body.to_owned();
        query.cursor = body.chars().count();
        query.typed_display = Some(body.to_owned());
        Ok(query)
    }

    fn query_shape(
        &self,
        table: &crate::shape::Table,
        keys: &str,
        typed: &str,
    ) -> Result<Query, ParseError> {
        // 五笔逐字输入模式：只按当前单字码段查询，`;` 是空码、`'` 是分隔符。
        let character = self.character_input && table.supports_character_input();
        let raw_keys = keys;
        let segment = character
            .then(|| super::shape_character_segment(raw_keys))
            .flatten();
        let keys = if character {
            segment.as_ref().map_or("", |segment| segment.code.as_str())
        } else {
            raw_keys
        };
        if !character && table.z_modes() {
            if let Some(rest_keys) = raw_keys.strip_prefix('z') {
                // 进 z 模式：记下会话，选中一个词后剩下的拼音没有 `z` 前缀了，也还按拼音查
                self.z_session.set(true);
                return self.query_shape_z(table, rest_keys, typed);
            }
            if self.z_session.get() {
                // z 模式的后续（选完第一个词、剩下的拼音继续匹配）：整串都当拼音
                return self.query_shape_z(table, raw_keys, typed);
            }
        }
        let lookup_keys: std::borrow::Cow<'_, str> = if table.cangjie_quick() {
            std::borrow::Cow::Owned(crate::shape::normalize_quick_input(keys))
        } else {
            std::borrow::Cow::Borrowed(keys)
        };
        let keys = lookup_keys.as_ref();
        let has_wildcard = table.wildcard() && keys.contains('z');
        let pattern: String = if has_wildcard {
            keys.chars()
                .map(|key| if key == 'z' { '*' } else { key })
                .collect()
        } else {
            keys.to_owned()
        };
        // 只有纯编码查询（非 z 模式、非通配）才记「这次是形码输入」，上屏时据此学用户词。
        if !has_wildcard {
            *self.shape_keys.borrow_mut() = Some(keys.to_owned());
        }
        let started = Instant::now();
        let basic_only = table.cangjie() && !self.shape_include_extended;
        let keep_text = |text: &str| !basic_only || crate::shape::is_basic_cjk_text(text);
        let entries: Vec<&crate::shape::Entry> = table
            .candidates_filtered(&pattern, crate::shape::MAX_CANDIDATES, |text| {
                keep_text(text)
            })
            .into_iter()
            .filter(|entry| {
                !table.filters_phrase(entry, keys.len())
                    && (!character || entry.text.chars().count() == 1)
            })
            .collect();
        let user_hits = if character {
            Vec::new()
        } else {
            self.learner
                .shape_words()
                .map(|words| words.candidates(keys))
                .unwrap_or_default()
                .into_iter()
                .filter(|(_, text, _)| keep_text(text))
                .collect::<Vec<_>>()
        };
        // 飞单大写词：第二码大写 → 4 字及以上；第三码大写 → 2–3 字。
        let uppercase: Vec<usize> = typed
            .chars()
            .enumerate()
            .filter(|(_, c)| c.is_ascii_uppercase())
            .map(|(index, _)| index)
            .collect();
        let length_filter: Option<(usize, Option<usize>)> = if table.extended_always() {
            if uppercase.contains(&3) {
                Some((4, Some(4)))
            } else if uppercase.contains(&2) {
                Some((5, None))
            } else {
                Some((1, None))
            }
        } else if uppercase.contains(&1) {
            Some((4, None))
        } else if uppercase.contains(&2) {
            Some((2, Some(3)))
        } else {
            None
        };
        let extended_hits = if !character
            && keys.len() == 4
            && keys.bytes().all(|byte| byte.is_ascii_lowercase())
            && let Some((min_chars, max_chars)) = length_filter
            && let Some(extended) = self.shape_extended.as_ref()
        {
            extended.candidates(keys, min_chars, max_chars, crate::shape::MAX_CANDIDATES)
        } else {
            Vec::new()
        };
        let mut items: Vec<Candidate> = Vec::with_capacity(
            user_hits.len() + extended_hits.len() + entries.len() + SHAPE_ENGLISH_CANDIDATES,
        );
        let mut weights =
            HashMap::with_capacity(user_hits.len() + extended_hits.len() + entries.len());
        for (code, text, weight) in user_hits {
            let text = text.to_owned();
            if table.candidate_dedup() && items.iter().any(|candidate| candidate.text == text) {
                continue;
            }
            weights.entry(text.clone()).or_insert(f64::from(weight));
            let auxiliary = self
                .shape_remaining_codes
                .then(|| remaining_shape_code(code, keys, has_wildcard))
                .flatten();
            items.push(Candidate {
                text,
                display: None,
                kind: CandidateKind::Chinese,
                syllables: vec![code.to_owned()],
                reading: None,
                auxiliary,
                auxiliary_typed: None,
                syllable_correction: None,
            });
        }
        for (text, weight) in extended_hits {
            let text = text.to_owned();
            weights.entry(text.clone()).or_insert(f64::from(weight));
            items.push(Candidate {
                text,
                display: None,
                kind: CandidateKind::Chinese,
                syllables: vec![keys.to_owned()],
                reading: None,
                auxiliary: None,
                auxiliary_typed: None,
                syllable_correction: None,
            });
        }
        // 一级简码：单键（不是通配）一定排第一，右侧画 `[①]`；五笔逐字输入模式严格按单字全码，不用一级简码。
        if !character
            && keys.len() == 1
            && !has_wildcard
            && let Some(text) = keys.chars().next().and_then(|key| table.level_one(key))
        {
            items.push(Candidate {
                text: text.to_owned(),
                display: None,
                kind: CandidateKind::Chinese,
                // 一级简码就是这一键：上屏时把敲的那一个键吃掉
                syllables: vec![keys.to_owned()],
                reading: None,
                auxiliary: Some("①".to_owned()),
                auxiliary_typed: None,
                syllable_correction: None,
            });
        }
        for entry in &entries {
            // 一级简码已经放过的字不再重复出；仓颉保留同一字的多码条目，但
            // 已由用户词给出的同一编码 + 同一文字不再重复列一遍。
            let same_code_text = items.iter().any(|candidate| {
                *candidate.text == *entry.text
                    && candidate
                        .syllables
                        .first()
                        .is_some_and(|code| code.as_str() == entry.code.as_ref())
            });
            if same_code_text
                || (table.candidate_dedup()
                    && items.iter().any(|candidate| *candidate.text == *entry.text))
            {
                continue;
            }
            weights
                .entry(entry.text.to_string())
                .or_insert(f64::from(entry.weight));
            let auxiliary = self
                .shape_remaining_codes
                .then(|| remaining_shape_code(&entry.code, keys, has_wildcard))
                .flatten();
            items.push(Candidate {
                text: entry.text.to_string(),
                display: None,
                kind: CandidateKind::Chinese,
                // 候选只对应一条完整编码：上屏时按它消耗敲的键（前缀也算），与双键拼音同一条路
                syllables: vec![entry.code.to_string()],
                reading: None,
                auxiliary,
                auxiliary_typed: None,
                syllable_correction: None,
            });
        }
        // 仓颉连续输入没有前缀命中时，按单字码自动拼成整句候选。
        if items.is_empty() && table.cangjie_sentence() && !has_wildcard && !character {
            for sentence in table.cangjie_sentences_filtered(keys, |text| keep_text(text)) {
                let text = sentence.text;
                weights.entry(text.clone()).or_insert(1.0);
                items.push(Candidate {
                    text,
                    display: None,
                    kind: CandidateKind::Chinese,
                    syllables: vec![keys.to_owned()],
                    reading: None,
                    auxiliary: None,
                    auxiliary_typed: None,
                    syllable_correction: None,
                });
            }
        }
        // 英文混输：按敲的键给英文词，追加在五笔候选后面（不参与五笔的排序）。通配码不掺英文。
        // 单键的英文补全没有意义、还要扫几千个词，所以两键起才出。
        if !character && self.shape_mixture_input && !has_wildcard && keys.len() >= 2 {
            for word in self.shape_english_candidates(keys) {
                if items
                    .iter()
                    .any(|candidate| candidate.text.eq_ignore_ascii_case(&word))
                {
                    continue;
                }
                items.push(Candidate {
                    text: word,
                    display: None,
                    kind: CandidateKind::English,
                    syllables: Vec::new(),
                    reading: None,
                    auxiliary: None,
                    auxiliary_typed: None,
                    syllable_correction: None,
                });
            }
        }
        if basic_only {
            items.retain(|item| {
                item.kind != CandidateKind::Chinese || crate::shape::is_basic_cjk_text(&item.text)
            });
        }
        items.truncate(crate::shape::MAX_CANDIDATES);
        if items.is_empty() {
            return Err(ParseError::NoSegmentation);
        }
        if !character && let Some(hints) = self.shape_hints.as_ref() {
            for item in &mut items {
                if item.kind == CandidateKind::Chinese && item.reading.is_none() {
                    item.reading = shape_hint_text(hints, &item.text, keys);
                }
            }
        }
        if !character && let Some(first) = items.first().map(|item| item.text.clone()) {
            let prompts = self.shape_prompt_candidates(table, keys, &first);
            if !prompts.is_empty() {
                let at = items.len().min(1);
                items.splice(at..at, prompts);
            }
        }
        items.truncate(crate::shape::MAX_CANDIDATES);
        let raw_display = self.composition.display_text();
        let display: String = if table.wildcard() {
            raw_display
                .chars()
                .map(|c| if c == 'z' { '*' } else { c })
                .collect()
        } else {
            raw_display
        };
        Ok(Query {
            segmentations: Vec::new(),
            display_segmentations: None,
            candidates: CandidateList { items },
            weights,
            // 形码没有「切不动的尾巴」：作用域整段就是编码，日志里的 pinyin 也记敲的原文
            tail: typed.to_owned(),
            text: display.clone(),
            cursor: self.composition.display_cursor(),
            rest: String::new(),
            timings: Timings {
                parse: Duration::ZERO,
                lookup: started.elapsed(),
                rank: Duration::ZERO,
            },
            correction: None,
            display_correction: None,
            typed_display: Some(display),
            expanded_pinyin: false,
            selected: String::new(),
        })
    }

    /// 声笔字 / 数选提示候选：`reading` 就是提示键，壳按这个键直接选中。
    ///
    /// - **声笔字**：输入单声母或「声母 + 任意 + 声母」时，用最后一个声母加五个笔画查单字，
    ///   把首选候选的末字换成这些字；
    /// - **数选**：飞天增强模式（`[Top] NumericHints`）在 1–3 码时用「输入 + 数字」查字词。
    fn shape_prompt_candidates(
        &self,
        table: &crate::shape::Table,
        keys: &str,
        first: &str,
    ) -> Vec<Candidate> {
        if self.shape_hints.is_none()
            || keys.is_empty()
            || !keys.chars().all(|c| c.is_ascii_lowercase())
        {
            return Vec::new();
        }
        let Some(last) = keys.chars().last() else {
            return Vec::new();
        };
        if !is_shengmu(last) {
            return Vec::new();
        }
        let length = keys.chars().count();
        let mut prompts = Vec::new();
        let mut seen = HashSet::new();
        let base = strip_last_char(first);
        // 声笔字：单声母，或声母 + 任意 + 声母。
        if length == 1
            || (length == 3
                && keys.chars().nth(1).is_some_and(|c| c.is_ascii_lowercase())
                && keys.chars().nth(2).is_some_and(is_shengmu))
        {
            for stroke in ['e', 'i', 'u', 'o', 'a'] {
                let code = format!("{last}{stroke}");
                let Some(text) = shape_exact_text(table, &code) else {
                    continue;
                };
                if text == first {
                    continue;
                }
                let text = format!("{base}{text}");
                if !seen.insert(text.clone()) {
                    continue;
                }
                prompts.push(shape_prompt_candidate(text, stroke, keys));
            }
        }
        // 数选：增强模式下查「输入 + 数字」。
        if table.numeric_hints() && length <= 3 {
            for digit in "2378914560".chars() {
                let code = format!("{keys}{digit}");
                let Some(text) = shape_exact_text(table, &code) else {
                    continue;
                };
                if text == first || !seen.insert(text.clone()) {
                    continue;
                }
                prompts.push(shape_prompt_candidate(text, digit, keys));
            }
        }
        prompts
    }

    /// z 模式：`z` 后面是一段临时拼音，候选由普通拼音引擎出，再标上当前形码方案的完整码
    /// （五笔完整码，或仓颉标准 / 速成码）。
    ///
    /// 反查码只在这里填（`Candidate::auxiliary`）：纯形码与拼音输入都不会显示它。
    fn query_shape_z(
        &self,
        table: &crate::shape::Table,
        rest_keys: &str,
        typed: &str,
    ) -> Result<Query, ParseError> {
        if rest_keys.is_empty() {
            return Err(ParseError::NoSegmentation);
        }
        // 和普通拼音同一条 `query_reading` 管线：模糊音（`fuzzy.expand`）与一处敲错的纠错读法照常生效。
        let mut query = self.query_phonetic(rest_keys, String::new(), Instant::now(), true)?;
        // 仓颉关闭扩展区时临时拼音候选也按基本区过滤（与纯仓颉一致）。
        if table.cangjie() && !self.shape_include_extended {
            query.candidates.items.retain(|candidate| {
                !matches!(
                    candidate.kind,
                    CandidateKind::Chinese | CandidateKind::Sentence
                ) || crate::shape::is_basic_cjk_text(&candidate.text)
            });
            if query.candidates.items.is_empty() {
                return Err(ParseError::NoSegmentation);
            }
        }
        for candidate in &mut query.candidates.items {
            if let Some(code) = table.code_of(&candidate.text) {
                candidate.auxiliary = Some(code.to_owned());
                candidate.auxiliary_typed = None;
            }
        }
        // 预编辑整段显示敲的原文（`zyunduo`），不插拼音分隔符；z 是模式键不是通配位，不换成 `*`
        let display = self.composition.display_text();
        query.segmentations.clear();
        query.text = display.clone();
        query.cursor = self.composition.display_cursor();
        query.rest = String::new();
        query.tail = typed.to_owned();
        query.typed_display = Some(display);
        query.expanded_pinyin = false;
        Ok(query)
    }

    /// 形码英文混输的英文候选：整段精确词在前，再按词频补全（不做拼错纠正）。
    ///
    /// 只用词表按前缀二分（`WordList::complete_entries`），不去扫整张表：一两个字母的补全也要便宜。
    fn shape_english_candidates(&self, keys: &str) -> Vec<String> {
        let lists = self.english_lists();
        let mut words: Vec<String> = Vec::new();
        if let Some(word) = lists.iter().find_map(|list| list.get(keys)) {
            words.push(word.to_owned());
        }
        let mut ranked: Vec<(u32, &str)> = lists
            .iter()
            .flat_map(|list| list.complete_entries(keys, SHAPE_ENGLISH_CANDIDATES))
            .map(|(_, word, frequency)| (frequency, word))
            .collect();
        ranked.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(right.1)));
        for (_, word) in ranked {
            if words.len() >= SHAPE_ENGLISH_CANDIDATES {
                break;
            }
            if !words.iter().any(|seen| seen.eq_ignore_ascii_case(word)) {
                words.push(word.to_owned());
            }
        }
        // 英文纠错：精确英文词命中时不纠；基本档查误拼表，强化档再补一次编辑距离内的词。
        let exact_hit = words
            .first()
            .is_some_and(|word| word.eq_ignore_ascii_case(keys));
        if self.english_correction != crate::english::EnglishCorrection::Off && !exact_hit {
            let strong = self.english_correction == crate::english::EnglishCorrection::Strong;
            let mut corrected: Vec<(u32, String)> = Vec::new();
            if keys.len() >= MIN_TYPO_LETTERS
                && let Some(typos) = &self.typos
            {
                for suggestion in typos.suggestions(keys) {
                    if let Some((word, frequency)) = lists.iter().find_map(|words| {
                        words
                            .get(suggestion)
                            .map(|word| (word.to_owned(), words.frequency(suggestion).unwrap_or(0)))
                    }) {
                        corrected.push((frequency, word));
                    }
                }
            }
            if strong
                && (MIN_EDIT_CORRECTION_LETTERS..=MAX_EDIT_CORRECTION_LETTERS).contains(&keys.len())
            {
                for (_edit, variant) in crate::correction::variants(keys) {
                    if let Some((word, frequency)) = lists.iter().find_map(|words| {
                        words
                            .get(&variant)
                            .map(|word| (word.to_owned(), words.frequency(&variant).unwrap_or(0)))
                    }) {
                        corrected.push((frequency, word));
                    }
                }
            }
            corrected.sort_by_key(|(frequency, _)| std::cmp::Reverse(*frequency));
            for (_, word) in corrected {
                if words.len() >= SHAPE_ENGLISH_CANDIDATES {
                    break;
                }
                if !words.iter().any(|seen| seen.eq_ignore_ascii_case(&word)) {
                    words.push(word);
                }
            }
        }
        words.truncate(SHAPE_ENGLISH_CANDIDATES);
        words
    }

    /// 双键拼音的查询：每种解法都按方案的切分跑一遍拼音侧的候选生成。
    ///
    /// **按键只按方案解释**：解法解出的音节序列直接当切分用（[`crate::shuangpin::Table::segmentations`]），
    /// 不再交给全键那套切分器自由切 —— 不认简拼、不再改刀、末尾音节也不放宽，否则按键会被读出方案
    /// 没解出来的音节（见 `docs/design/input-schemes.md` §6）。
    /// 同键多义会有几种解法，逐个试、取第一个能出候选的 —— 非法那一支自然落选。
    ///
    /// **英文**：`allow_extras=false`（快捷候选与英文尾段都不掺）；`english` = `.cfg` 的「中英混合输入」
    /// （`use_input_scheme.cfg` 的 `mixture_input`，缺省开），开着才**按敲的原始按键**匹配英文词
    /// （整段英文词 + 前缀补全，**不纠错**）；关着一律不匹配（见 [`Self::push_english`]）。
    ///
    /// 开了辅助码时**第一个键敲了大写**（Caps Lock / Shift 卡着）→ 只把那个键压成小写，**后面照旧**：
    /// 大写只能当辅助码，开头一个大写本来整段都切不出来；后面的辅助码（`YpdoYP`）照样认。
    /// 候选窗里也跟着显示小写那一份。
    fn query_shuangpin(
        &self,
        table: &crate::shuangpin::Table,
        keys: &str,
        rest: &str,
        start: Instant,
    ) -> Result<Query, ParseError> {
        let english = self.shuangpin_mixture_input;
        let lowered = table.lowered_leading_key(keys);
        let keys = lowered.as_ref();
        // 半字辅助码（双前 / 双后 / 首尾）：断句只看**末尾**那串大写，中间那些大写直接丢掉
        // （`keys` 仍是原始按键：拼音行的原始显示与「中英混合输入」照旧读它）
        let reading_keys = crate::auxiliary::keys_for_reading(keys, self.auxiliary_mode);
        let reading_keys = reading_keys.as_ref();
        let expansions = table.expand_with_abbreviations(reading_keys, self.use_jian_pin);
        let mut segmentations = Vec::new();
        let mut spans = Vec::new();
        let mut primary_pinyin: Option<String> = None;
        for expansion in expansions {
            let expansion_segmentations = table.segmentations(&expansion);
            if expansion_segmentations.is_empty() {
                continue;
            }
            if primary_pinyin.is_none() {
                primary_pinyin = Some(expansion.to_pinyin());
            }
            for segmentation in expansion_segmentations {
                let count = segmentation.syllables.len();
                let mut segmentation_spans = Vec::with_capacity(count + 1);
                segmentation_spans.push(0);
                let mut total = 0;
                for length in &expansion.key_lens {
                    total += usize::from(*length);
                    segmentation_spans.push(total);
                }
                while segmentation_spans.len() <= count {
                    total += 1 + expansion.trailing_auxiliary.chars().count();
                    segmentation_spans.push(total);
                }
                segmentation_spans.truncate(count + 1);
                segmentations.push(segmentation);
                spans.push(segmentation_spans);
            }
        }
        // 一种读法都没有：**不再按全拼读一遍** —— 双键拼音下的按键不是拼音字母，
        // 按全拼读就是「另一种解释」。开着「中英混合输入」时原始按键照样查英文词。
        if segmentations.is_empty() {
            if !english {
                return Err(ParseError::NoSegmentation);
            }
            let query = self.english_only_query(keys, rest.to_owned(), start);
            if query.candidates.items.is_empty() {
                return Err(ParseError::NoSegmentation);
            }
            return self.shuangpin_display(table, keys, query);
        }
        let pinyin = primary_pinyin.unwrap_or_default();
        let key_count = reading_keys
            .chars()
            .filter(|character| *character != '\'')
            .count();
        let reading = Reading {
            segmentations,
            spans,
            key_count,
        };
        let mut query = match self.query_reading(
            &pinyin,
            Some(reading),
            rest.to_owned(),
            start,
            false,
            english,
        ) {
            Ok(query) => query,
            Err(error) => {
                if !english {
                    return Err(error);
                }
                let query = self.english_only_query(keys, rest.to_owned(), start);
                if query.candidates.items.is_empty() {
                    return Err(error);
                }
                return self.shuangpin_display(table, keys, query);
            }
        };
        // 配置要求显示原始按键：候选照旧按展开后的拼音出，拼音行按敲的显示（大小写按敲的来），
        // 音节之间补上半角 `'` —— 光给一串按键看不出打了几段
        if self.show_raw_input {
            let marked = query
                .segmentations
                .first()
                .and_then(|segmentation| {
                    table.typed_marked_segmentation(keys, &segmentation.syllables)
                })
                .unwrap_or_else(|| table.typed_marked(keys));
            query.typed_display = Some(marked);
        } else {
            // 关掉时拼音行显示**展开后的完整拼音**（`es` → `shou`）：显示串的字母跟敲的按键对不上，
            // 光标得按「作用域那一整段显示完」算（`expanded_pinyin`）；也不能让 Shift 那套显示串顶上来 ——
            // 它按展开后的拼音长度去切按键串，切出来是乱的。
            query.typed_display = None;
            query.expanded_pinyin = true;
        }
        // 辅助码：只筛选（不排序）——「先找词、没词再拼字」**逐字对应**，不过关的候选直接丢掉。
        // 半字那三种方式改用**末尾那串大写的最后两位**，跟候选自己推出来的码比（见 `crate::auxiliary`）。
        let derived_code = crate::auxiliary::trailing_pair(keys);
        if let Some(codes) = self.auxiliary_codes.as_deref()
            && table.auxiliary
        {
            if self.auxiliary_mode.is_derived() {
                let typed = derived_code.as_deref().unwrap_or_default();
                query.candidates.items.retain(|candidate| {
                    crate::auxiliary::keeps_derived(
                        &candidate.text,
                        typed,
                        codes,
                        self.auxiliary_mode,
                    )
                });
            } else {
                query.candidates.items.retain(|candidate| {
                    match table.typed_auxiliary_for_syllables(keys, &candidate.syllables) {
                        Some((typed, _)) => keeps_candidate(candidate, &typed, codes),
                        None => candidate.syllables.is_empty(),
                    }
                });
            }
        }
        // 候选右侧要显示的辅助码：
        // - 逐字方式：作用域里**光标前那个音节**对应的那个字（`ai|qg` 显示「爱」的码、`aiqg|` 显示「情」的码）；
        // - 半字方式：**每个候选自己**推出来的那条码（跟光标位置无关）。
        // 两种情况都带上「已经敲上」的前几位（候选窗口画下划线）；填不填与显示设置无关 ——
        // 画不画由平台层看设置决定。
        if table.auxiliary
            && let Some(codes) = self.auxiliary_codes.as_deref()
        {
            if self.auxiliary_mode.is_derived() {
                let typed = derived_code.as_deref().unwrap_or_default();
                for candidate in &mut query.candidates.items {
                    if let Some((code, typed)) = crate::auxiliary::derived_auxiliary(
                        &candidate.text,
                        typed,
                        codes,
                        self.auxiliary_mode,
                    ) {
                        candidate.auxiliary = Some(code);
                        candidate.auxiliary_typed = typed;
                    }
                }
            } else {
                for candidate in &mut query.candidates.items {
                    if let Some((typed, true)) =
                        table.typed_auxiliary_for_syllables(keys, &candidate.syllables)
                        && !candidate.syllables.is_empty()
                    {
                        let related = candidate.syllables.len() - 1;
                        if let Some((code, typed)) =
                            candidate_auxiliary(candidate, related, &typed, codes)
                        {
                            candidate.auxiliary = Some(code);
                            candidate.auxiliary_typed = typed;
                        }
                    }
                }
            }
        }
        Ok(query)
    }

    fn shuangpin_display(
        &self,
        table: &crate::shuangpin::Table,
        keys: &str,
        mut query: Query,
    ) -> Result<Query, ParseError> {
        if self.show_raw_input {
            query.typed_display = Some(table.typed_marked(keys));
        } else {
            query.typed_display = None;
            query.expanded_pinyin = true;
        }
        Ok(query)
    }

    /// 拼音侧的候选生成：整段作用域是一串读音。
    ///
    /// `allow_extras` 决定要不要上「外挂」：中英混输的英文尾段（`woxiangxuehaorust`）与按原始按键认的
    /// 快捷候选（表达式 `v1+2`、日期 `rq`）—— 这两样只在全键拼音下有效。整段英文词与英文补全另看
    /// 「中英文混合输入」（全键拼音读 `[input] mixture_input`，双键拼音读 `use_input_scheme.cfg`）。
    fn query_phonetic(
        &self,
        keys: &str,
        rest: String,
        start: Instant,
        allow_extras: bool,
    ) -> Result<Query, ParseError> {
        self.query_reading(keys, None, rest, start, allow_extras, self.mixture_input)
    }

    /// 单字的全局用户权重是按“字”累计的，多音字的不同读音会互相串味：
    /// 常选 `de` 的“的”会把 `di` 也抬高。单字只保留输入串相关的 `choice_weight`
    /// （排序闭包里另算），这里不再乘全局字权重；多字词仍按整词权重。
    fn learned_weight(&self, text: &str) -> f64 {
        if text.chars().count() <= 1 {
            1.0
        } else {
            self.learner.rank_weight(text)
        }
    }

    /// 同 [`Self::query_phonetic`]，但 `reading` 给定时**不再自己切**：它就是这一段读音的切分
    /// （双键拼音把方案解出的音节直接交进来）。同一段按键的几种切法放在一起按**并集**查
    /// （尾巴上那半个音节的几种可能各算一份切分）。
    ///
    /// 这时候简拼、末尾音节的放宽、一处编辑的纠错读法都不参与 —— 它们都会从同一串字母里凑出
    /// **方案没解出来的读法**。模糊音照旧（那是用户自己配的读音习惯）。
    ///
    /// `english` 为真时**按敲的原始按键匹配英文词**（整段英文词 + 前缀补全 + 配置档位的纠错）：
    /// 全键拼音传配置里的「中英文混合输入」、双键拼音传 `.cfg` 里那一份（见 [`Self::push_english`]）。
    /// 它只放行「整段英文词 + 英文补全」，不放英文尾段与快捷候选（那两样看 `allow_extras`）。
    fn query_reading(
        &self,
        keys: &str,
        reading: Option<Reading>,
        rest: String,
        start: Instant,
        allow_extras: bool,
        english: bool,
    ) -> Result<Query, ParseError> {
        let strict = reading.is_some();
        let scope: &str = keys;
        // 中英混杂词（`feng kuang d i s s` / `u p zhu`）按原始按键逐字母对齐；解析器的音节切分
        // 会把 `d i s s` 并成 `di s s` 或切不动 `u/i/v`，所以单独查一遍。全拼里有大写字母时
        // 它是独立的英文字面量（`Cweichudao` 的 `C` 不在缓冲区），要用带字面量的原样作用域查。
        let mixed_scope = if keys == self.composition.scope() {
            self.composition.typed_scope()
        } else {
            keys.to_owned()
        };
        let mixed_letters = mixed_scope.chars().filter(|c| *c != '\'').count();
        let mixed_hits = self.lookup_mixed_all(&mixed_scope);
        // 末尾是英文词（`woxiangxuehaorust`）：拼音候选与整句只按头段算，尾段整个跟在整句后面。
        // 整段也能读成拼音时（`database`、`…rust` 当简拼）两种读法比分，英文赢了才按头段算，
        // 输了整段按拼音读、英文读法排在拼音整句后面
        let english_tail = allow_extras
            .then(|| self.split_english_tail(keys))
            .flatten();
        let head_wins = english_tail
            .as_ref()
            .is_some_and(|t| !t.competes || self.mixed_beats_plain(keys, t));
        let (mut reading_spans, key_count) = reading
            .as_ref()
            .map(|reading| (reading.spans.clone(), reading.key_count))
            .unwrap_or_default();
        let parsed = match &reading {
            Some(reading) => Ok((reading.segmentations.clone(), "")),
            None => match &english_tail {
                Some(tail) if head_wins => {
                    parser::segment_with(&keys[..tail.head_len], self.use_jian_pin).map(|s| (s, ""))
                }
                _ => segment_longest_prefix(keys, self.use_jian_pin),
            },
        };
        // 中英混合（`ni'de'dian'nao'cpu'xing'hao'shi'shen'me`）：纯拼音切不动、留下尾巴、
        // 或切出「中间没打完的音节」（`cpu` 被读成 `c…` + `pu`）时才试。
        // 整段重新切成「拼音音节 + 英文词」，英文词进词图与汉字一起由整句模型排；
        // 结果作为一条整句候选插进候选池，词级候选照常保留（见下面入池处）。
        let plain_ok = match &parsed {
            Ok((segments, tail)) => {
                !segments.is_empty() && !correction::unlikely_pinyin(segments.first(), tail)
            }
            Err(_) => false,
        };
        // 连第一个字母都切不动（`impor`）：拼音这边没戏，但英文词 / 补全、快捷候选还可以有
        let mixed_anchor = mixed_anchor(&parsed);
        let (mut segmentations, tail) = match parsed {
            Ok(parsed) => parsed,
            Err(error) => {
                if let Some(first) = mixed_hits.first() {
                    let syllables = first
                        .syllables()
                        .map(crate::parser::Syllable::complete)
                        .collect();
                    (vec![Segmentation { syllables }], "")
                } else {
                    // 整段拼音切不动、但按中英混合（如开头大写英文词 `GitHub上下载`）能切成
                    // 「英文词 + 拼音」时直接出这条整句；不然会先在 english_only_query 里查不到而报错。
                    if allow_extras
                        && !self.sentence_delay_pending()
                        && let Some((candidate, weight, _score)) = self.mixed_candidate(keys, None)
                    {
                        return Ok(self.mixed_only_query(candidate, weight, keys, rest, start));
                    }
                    if !english {
                        return Err(error);
                    }
                    let query = self.english_only_query(keys, rest, start);
                    if query.candidates.items.is_empty() {
                        return Err(error);
                    }
                    return Ok(query);
                }
            }
        };
        if strict {
            self.rank_reading_segmentations(&mut segmentations, &mut reading_spans, key_count);
        }
        // 有一种切法全是完整音节时，别的切法里拆开的音节（`yanpai` 拆成 `y an pai`）多半不是用户的意思
        let clean = segmentations.iter().any(|segmentation| {
            segmentation
                .syllables
                .iter()
                .all(|syllable| syllable.complete)
        });
        // 至少有一种切法前面的音节全是完整的（仅末音节可能还没打完）：这种输入下，别条切法把前面
        // 完整音节拆碎产生的不完整前缀同样属于拆开音节的读法，不伪装成正常前缀。
        let has_unsplit_prefix = segmentations.iter().any(|segmentation| {
            segmentation.syllables[..segmentation.syllables.len().saturating_sub(1)]
                .iter()
                .all(|syllable| syllable.complete)
        });
        let unlikely = correction::unlikely_pinyin(segmentations.first(), tail)
            || correction::trailing_single_letter(segmentations.first());
        // 仅末尾落单字母时只试换位，省每键的变体枚举开销
        let substitutes = correction::unlikely_pinyin(segmentations.first(), tail);
        let parse = start.elapsed();

        // 中英混合的整句：拼音读法在某一格「出问题」（中间没打完的音节、或切不动留下的尾巴）时，
        // 若那段字母正好是词表里的英文词，就把它当词图里的一个词重新整句。只有英文词盖住出问题那一格
        // 才收：别处的英文词（`me` / `an` 这类也拼得出来的）不足以推翻正常的拼音读法。
        // 有大写字母段（`CPU` / `API`）时也要试：大写段按英文文字读，不按拼音读。
        let mixed = if allow_extras
            && (!plain_ok
                || self.composition.has_uppercase_run()
                || self.composition.has_literals())
            && !self.sentence_delay_pending()
        {
            self.mixed_candidate(keys, mixed_anchor)
        } else {
            None
        };

        let start = Instant::now();
        let mut scored = Vec::new();
        // 不同切分共享很多前缀（`zh g d o…` 的各种切法前几段一样），同一次查询里同一个模式只查一遍
        let mut memo: HashMap<String, Vec<Match<'_>>> = HashMap::new();
        // 原样输入本身能否整段对一个词（决定纠错读法要不要回补折扣）
        let scope_letters: usize = scope.chars().filter(|c| *c != '\'').count();
        // 一两个字母时限制每个音节键的命中数，避免把十几万个词全评分一遍；更长的输入不受影响。
        let per_key = if scope_letters <= 2 {
            SHORT_PREFIX_PER_KEY
        } else {
            usize::MAX
        };
        let mut original_exact = false;
        // 每种切分里最强的“正好覆盖整个切分”的词；内部候选流程沿用它保持原有排序。
        let mut segmentation_quality: Vec<Option<(u32, usize)>> = vec![None; segmentations.len()];
        // 只给输入字母串显示用的严格匹配（音节写法完全一致、不是模糊音 / 前后缀扩展）最高原始词频。
        let mut strict_quality: Vec<Option<u32>> = vec![None; segmentations.len()];
        let lookup_count = if strict {
            segmentations.len().min(CANDIDATE_READING_LIMIT)
        } else {
            segmentations.len()
        };
        for (segmentation_index, segmentation) in
            segmentations.iter().take(lookup_count).enumerate()
        {
            let mut patterns = segmentation.patterns();
            let count = patterns.len();
            let last = &segmentation.syllables[count - 1];
            // 最后一个音节即使打完了也可能还没打完（`xia` 可能是 `xiang` 的前缀），按前缀查。
            // 交进来的读法不放宽：音节是方案解出来的，按键不会让它再长。
            if !strict && last.complete && parser::is_syllable_prefix(&last.text) {
                patterns[count - 1].complete = false;
            }
            // 双拼下能进入切分列表的含简拼读法来自断尾兜底或「始终允许简拼」，不是全拼把完整音节
            // 拆碎，不标成 `split`，免得被 `arrange` 按编辑距离扔到生僻单字之后
            let whole_split = clean
                && self.shuangpin.is_none()
                && segmentation
                    .syllables
                    .iter()
                    .any(|syllable| !syllable.complete);
            // 覆盖多少：交进来的读法按**按键数**（同一段按键的几种切法得用同一把尺子），
            // 自己切的那种按读法里的字母数
            let coverage = match reading_spans.get(segmentation_index) {
                Some(spans) => spans
                    .get(count)
                    .copied()
                    .or_else(|| spans.last().copied())
                    .unwrap_or(0),
                None => segmentation.letters(),
            };
            // 词级候选只按敲的原样与模糊音查；一处编辑的纠错读法由 [`Self::correction_readings`] 另加
            let expanded = self.fuzzy.expand(&patterns);
            let positions = expanded.positions();
            let abbreviated = abbreviated_count(&patterns);
            let hits = if count == 1 && !last.complete {
                // 只打了一个还没打完的音节（`z` / `zh`）：多音节词等打完这个音节再收，
                // 否则 `z` 会把十几万个两字以上的词全评分一遍。完整音节（`ni` / `kai`）不受影响。
                self.lookup_all_short(&positions, per_key, 1)
            } else {
                self.lookup_all_limited(&positions, per_key)
            };
            scored.reserve(hits.len());
            for hit in hits {
                if hit.exact && segmentation.letters() == scope_letters {
                    original_exact = true;
                }
                if hit.exact {
                    let quality = segmentation_quality[segmentation_index].get_or_insert((0, 0));
                    if hit.frequency > quality.0
                        || (hit.frequency == quality.0 && hit.text.len() > quality.1)
                    {
                        *quality = (hit.frequency, hit.text.len());
                    }
                }
                let penalty = expanded.penalty(hit.syllables());
                if !strict && hit.exact && penalty == 0.0 {
                    let mut matched = hit.syllables();
                    let strict_match = segmentation.syllables.iter().all(|syllable| {
                        syllable.complete
                            && matched.next().is_some_and(|typed| {
                                cloudime_dictionary::canonical_syllable(&syllable.text)
                                    == cloudime_dictionary::canonical_syllable(typed)
                            })
                    }) && matched.next().is_none();
                    if strict_match
                        && strict_quality[segmentation_index]
                            .is_none_or(|best| hit.frequency > best)
                    {
                        strict_quality[segmentation_index] = Some(hit.frequency);
                    }
                }
                scored.push(Scored {
                    coverage,
                    full_last: last.complete
                        && hit.syllables().nth(count - 1) == Some(patterns[count - 1].text),
                    abbreviated,
                    reading_syllables: count,
                    tier: u8::from(penalty > 0.0),
                    split: whole_split,
                    correction: (-penalty).exp(),
                    weight: self.learned_weight(hit.text),
                    proofreading: None,
                    correction_id: None,
                    hit,
                });
            }
            // 输入的前缀也出候选（`kaifazhe` → 开发、开），否则长句没法逐词上屏。
            // 只收音节数正好等于前缀长度的词，更长的词会与输入后面的音节冲突。
            // 前缀不含最后一个位置，因此可复用上面的扩展结果。
            for prefix_len in (1..count).rev() {
                let prefix = &patterns[..prefix_len];
                let prefix_letters: usize = prefix.iter().map(|p| p.text.len()).sum();
                let coverage = match reading_spans.get(segmentation_index) {
                    Some(spans) => spans.get(prefix_len).copied().unwrap_or(prefix_letters),
                    None => prefix_letters,
                };
                let prefix_split = whole_split
                    || (self.shuangpin.is_none()
                        && has_unsplit_prefix
                        && prefix.iter().any(|pattern| !pattern.complete));
                let hits = memo.entry(pattern_key(prefix)).or_insert_with(|| {
                    self.lookup_exact_all_limited(&positions[..prefix_len], per_key)
                });
                let abbreviated = abbreviated_count(prefix);
                for hit in hits.iter().copied() {
                    let penalty = expanded.penalty(hit.syllables());
                    scored.push(Scored {
                        // 对整个输入来说它不是精确命中，只是覆盖了前面一部分
                        hit: Match {
                            exact: false,
                            ..hit
                        },
                        coverage,
                        // 前缀词的读法在覆盖到的那一段里是完整的，末音节自然对得上
                        full_last: true,
                        abbreviated,
                        reading_syllables: prefix_len,
                        tier: u8::from(penalty > 0.0),
                        split: prefix_split,
                        correction: (-penalty).exp(),
                        weight: self.learned_weight(hit.text),
                        proofreading: None,
                        correction_id: None,
                    });
                }
            }
        }
        if !mixed_hits.is_empty() {
            original_exact = true;
            for hit in mixed_hits {
                scored.push(Scored {
                    coverage: mixed_letters,
                    full_last: true,
                    abbreviated: 0,
                    reading_syllables: hit.syllable_count(),
                    tier: 0,
                    split: false,
                    correction: 1.0,
                    weight: self.learned_weight(hit.text),
                    proofreading: None,
                    correction_id: None,
                    hit,
                });
            }
        }
        // `arrange` 的类别重排要用到的量：整段输入覆盖的字母数、完整音节的字母数、
        // 首选切分首音节的字母数，以及首选切分的读音串。按解析器给出的切分顺序算，
        // 不随后面按词库质量挪动切分而改变。
        let segmentation_span = |index: usize, syllables: usize| -> usize {
            match reading_spans.get(index) {
                Some(spans) => spans
                    .get(syllables)
                    .copied()
                    .or_else(|| spans.last().copied())
                    .unwrap_or(0),
                None => segmentations[index]
                    .syllables
                    .iter()
                    .take(syllables)
                    .map(|syllable| syllable.text.len())
                    .sum(),
            }
        };
        let whole = (0..segmentations.len())
            .map(|index| segmentation_span(index, segmentations[index].syllables.len()))
            .max()
            .unwrap_or(0);
        let first = if segmentations.is_empty() {
            0
        } else {
            segmentation_span(0, 1)
        };
        let complete = if clean {
            whole
        } else {
            segmentations.first().map_or(whole, |segmentation| {
                let count = if segmentation.last_is_partial() {
                    segmentation.syllables.len().saturating_sub(1)
                } else {
                    segmentation.syllables.len()
                };
                segmentation_span(0, count)
            })
        };
        let typed: String = segmentations
            .first()
            .map_or_else(String::new, |segmentation| {
                segmentation
                    .syllables
                    .iter()
                    .map(|syllable| syllable.text.as_str())
                    .collect()
            });
        let arrange_context = arrange::ArrangeContext {
            whole,
            complete,
            first,
            clean,
            typed,
        };
        // 输入字母串显示用切分顺序（只影响 preedit 的半角单引号位置，不参与候选匹配）：
        // 1. 能不切分就不切分（音节数少优先，`xian` 不因为命中 西安 就显示成 `xi'an`）；
        // 2. 同音节数 / 同完整度的歧义切分，取严格匹配候选项原始词频最高者对应的切分
        //    （`shangou` 比较 `shan'gou` 与 `shang'ou` 各自最高词频）。
        let display_segmentations = if strict {
            None
        } else {
            let mut order: Vec<usize> = (0..segmentations.len()).collect();
            order.sort_by(|&a, &b| {
                segmentations[a]
                    .syllables
                    .len()
                    .cmp(&segmentations[b].syllables.len())
                    .then_with(|| {
                        segmentations[a]
                            .incomplete_count()
                            .cmp(&segmentations[b].incomplete_count())
                    })
                    .then_with(|| strict_quality[b].cmp(&strict_quality[a]))
                    .then_with(|| a.cmp(&b))
            });
            Some(
                order
                    .into_iter()
                    .map(|index| segmentations[index].clone())
                    .collect(),
            )
        };
        // 词库能证明某种切分更像一个词时，把它挪到最前：`shangou` 的 `shan gou`（山沟）
        // 要压过解析器按“最长音节”先给出的 `shang ou`。没有精确命中的切分保持原顺序。
        // 有完整切分时，残缺切分（`jin` 被词库里的 `ji n…` 命中 机能）不能靠词频压过完整音节。
        tracing::debug!(
            scored = scored.len(),
            segmentations = segmentations.len(),
            "候选池"
        );
        if !strict {
            let mut order: Vec<usize> = (0..segmentations.len()).collect();
            order.sort_by(|&a, &b| {
                let complete_a = segmentations[a].incomplete_count() == 0;
                let complete_b = segmentations[b].incomplete_count() == 0;
                let qa = segmentation_quality[a].unwrap_or((0, 0));
                let qb = segmentation_quality[b].unwrap_or((0, 0));
                complete_b
                    .cmp(&complete_a)
                    .then_with(|| qb.0.cmp(&qa.0))
                    .then_with(|| qb.1.cmp(&qa.1))
                    .then_with(|| a.cmp(&b))
            });
            let mut slots: Vec<Option<Segmentation>> = std::mem::take(&mut segmentations)
                .into_iter()
                .map(Some)
                .collect();
            segmentations = order
                .into_iter()
                .map(|index| slots[index].take().expect("切分索引有效"))
                .collect();
        }
        // 原样能整段对上（有音节数正好拼满整段的精确命中，或自定义短语的输入码正好是整段）
        let original_matches =
            original_exact || self.custom_phrases.iter().any(|p| p.code == scope);
        // 拼音「不像话」时把一处编辑的纠错读法作为额外读法加进同一个候选池，按权重打折。
        // 原样输入本身就能整段拼出一个词时（`Cpan` 的 C盘）不再纠：那多半是简拼 / 字母混输，
        // 一处编辑只会用一个补出来的字母凑出别的词，凭更多覆盖字母把原样的词挤下去。
        // 交进来的读法不纠：那串字母不是用户敲的（按键才对），「敲错一个字母」无从谈起。
        let mut display_corrections: Vec<crate::correction::Correction> = Vec::new();
        if !strict && unlikely && !original_matches {
            for (correction, factor) in self.correction_hits(scope, original_matches, substitutes) {
                let patterns = reading_positions(&correction.segmentation);
                let positions: Vec<Vec<cloudime_dictionary::SyllablePattern<'_>>> =
                    patterns.iter().map(|p| vec![*p]).collect();
                let count = patterns.len();
                let letters: usize = patterns.iter().map(|p| p.text.len()).sum();
                let last = &correction.segmentation.syllables[count - 1];
                let abbreviated = abbreviated_count(&patterns);
                let hits = if count == 1 && !last.complete {
                    self.lookup_all_short(&positions, per_key, 1)
                } else {
                    self.lookup_all_limited(&positions, per_key)
                };
                let correction_id = (!hits.is_empty()).then(|| {
                    let id = display_corrections.len();
                    display_corrections.push(correction.clone());
                    id
                });
                for hit in hits {
                    scored.push(Scored {
                        coverage: letters,
                        full_last: last.complete
                            && hit.syllables().nth(count - 1) == Some(patterns[count - 1].text),
                        abbreviated,
                        reading_syllables: count,
                        tier: 2,
                        split: false,
                        correction: factor,
                        weight: self.learned_weight(hit.text),
                        proofreading: None,
                        correction_id,
                        hit,
                    });
                }
            }
        }
        // 中文音节纠错表：整段输入正好是某条规则的错误读音时，把正确词按 90% 权重放进池子。
        // 候选的 syllables 仍用错误读音，上屏按用户实际敲的音节消耗；标注另存。
        if !self.syllable_corrections.is_empty() {
            let letters = scope.chars().filter(|c| *c != '\'').count();
            for (index, rule) in self.syllable_corrections.matches(scope) {
                let positions: Vec<Vec<cloudime_dictionary::SyllablePattern<'_>>> = rule
                    .correct
                    .iter()
                    .map(|syllable| vec![cloudime_dictionary::SyllablePattern::complete(syllable)])
                    .collect();
                let hits = self.lookup_exact_all_limited(&positions, per_key);
                for hit in hits {
                    if hit.text != rule.word {
                        continue;
                    }
                    scored.push(Scored {
                        coverage: letters,
                        full_last: true,
                        abbreviated: 0,
                        reading_syllables: rule.correct.len(),
                        tier: 0,
                        split: false,
                        correction: 0.9,
                        weight: self.learned_weight(&rule.word),
                        proofreading: Some(index),
                        correction_id: None,
                        hit,
                    });
                }
            }
        }
        let lookup = start.elapsed();

        // 脚本给的加权 / 降权（`Engine::set_word_adjustments`）：乘进用户权重因子那一层，
        // 结构键、读法层级、纠错与联想折扣都不动 —— 排序规则仍在 Core，脚本只调参数。
        if !self.word_adjustments.is_empty() {
            for item in &mut scored {
                if let Some(factor) = self.word_adjustments.get(item.hit.text) {
                    item.weight *= factor;
                }
            }
        }

        let start = Instant::now();
        // 再往后翻也翻不到的候选不必再造：单字母简拼能命中两万个词，排完序只留前面这些。
        // 同输入串（候选覆盖的那段字母）下选过的优先；上下文是上一个上屏的词（句首为 None）
        let log_total = (self.total_frequency() as f64).max(1.0).ln();
        let letters = choice_key(scope, scope.len());
        // 有不拆音节、盖住整段的词时，拆开完整音节产生的短前缀（`gongfang` → `g…`）不继承
        // 单/双字母选词记录；完整全拼下无原样整词时，拆读产生的多字部分前缀（`yanpai` 的
        // `y… an` 议案）同样不继承 `y` / `ya` / `yan` 等短键记录，防止借短键权重越级。
        let worded = scored
            .iter()
            .any(|item| !item.split && item.coverage >= whole);
        let splits_first = |item: &Scored<'_>| {
            item.split || (item.coverage <= first && item.hit.text.chars().count() > 1)
        };
        let choose = |item: &Scored<'_>| {
            let suppress_split = (worded && item.coverage < whole && splits_first(item))
                || (clean
                    && item.split
                    && item.coverage < whole
                    && item.hit.text.chars().count() > 1);
            if suppress_split {
                return 0;
            }
            let covered = item.coverage.min(letters.len());
            letters.get(..covered).map_or(0, |input| {
                self.choice_weight_with_reading(input, item.hit.text, Some(item.hit.pinyin))
            })
        };
        // 紧接着数字时，单位词的选择次数按同音里选得最多的算，先后由得分定：选择次数不分前面有没有数字，
        // 平时常打的 好、可 会一直压着 号、克
        let most_chosen = self.has_adjacent_number().then(|| {
            scored
                .iter()
                .filter(|item| item.coverage >= scope_letters)
                .map(choose)
                .max()
                .unwrap_or(0)
        });
        let ranked = ranking::rank(
            &mut scored,
            MAX_CANDIDATES,
            self.association_counts(),
            log_total,
            |item| {
                let choice = choose(item);
                let log_prob = sentence::transition_log_prob(
                    &*self.language_model,
                    self.personal(),
                    self.chain.context(),
                    item.hit.text,
                    sentence::fallback_log_prob(item.hit.frequency, log_total),
                );
                let unit = most_chosen.filter(|_| {
                    item.coverage >= scope_letters
                        && item.hit.exact
                        && item.full_last
                        && item.abbreviated == 0
                        && item.tier == 0
                        && item.proofreading.is_none()
                        && item.correction_id.is_none()
                        && super::digit_context::is_unit(item.hit.text)
                });
                match unit {
                    Some(most_chosen) => (
                        choice.max(most_chosen),
                        log_prob + super::digit_context::DIGIT_UNIT_BONUS,
                    ),
                    None => (choice, log_prob),
                }
            },
        );
        let display_correction = ranked
            .iter()
            .find_map(|(item, _)| item.correction_id)
            .and_then(|id| display_corrections.get(id).cloned());
        let mut word_meta: HashMap<String, arrange::WordMeta> =
            HashMap::with_capacity(ranked.len());
        let mut pool: Vec<(Candidate, PoolRank)> = ranked
            .iter()
            .map(|(item, weight)| {
                word_meta.insert(
                    item.hit.text.to_owned(),
                    arrange::WordMeta {
                        split: item.split,
                        coverage: item.coverage,
                        exact: item.hit.exact,
                        full_last: item.full_last,
                        tier: item.tier,
                        chosen: choose(item) > 0,
                    },
                );
                let mut candidate = chinese_candidate(item);
                if let Some(rule) = item
                    .proofreading
                    .and_then(|index| self.syllable_corrections.get(index))
                {
                    candidate.syllables = rule.wrong.clone();
                    let marks: Vec<crate::candidate::SyllableCorrectionMark> = rule
                        .differences()
                        .map(
                            |(char_index, pinyin)| crate::candidate::SyllableCorrectionMark {
                                char_index,
                                pinyin: pinyin.to_owned(),
                            },
                        )
                        .collect();
                    if !marks.is_empty() {
                        candidate.syllable_correction = Some(marks);
                    }
                }
                (
                    candidate,
                    (
                        item.coverage,
                        item.abbreviated,
                        item.full_last,
                        item.hit.exact,
                        item.tier,
                        *weight,
                        0,
                    ),
                )
            })
            .collect();
        // 整句候选与词候选进同一个池子（同文本同读音不重复插；同文本不同读音的去掉词级那条）
        self.push_sentences(&mut pool, &segmentations, english_tail.as_ref(), head_wins);
        // 全拼完整输入的跨音节换位备选：`limaina` 的 `mai'na` 修成 `mian'a`；
        // 只在原样整句由弱词组成且修过的整句明显更好时生成，稍后插到前排备选位，不抢首选。
        let boundary_candidate = if !strict
            && english_tail.is_none()
            && !self.sentence_delay_pending()
            && let Some(best) = segmentations.first()
        {
            let patterns = best.patterns();
            self.convert_sentence_cached(&patterns)
                .and_then(|raw| self.boundary_transpose_candidate(scope, &patterns, &raw))
        } else {
            None
        };
        let has_mixed = mixed.is_some();
        // 中英混合的整句：拼音切分本身不完整（`cpu` 被读成 `c…`）时它比拼音读法更解释得通。
        // 长输入里它是句子的一部分（`ni'de'dian'nao'cpu'xing'hao…` 的 CPU 该排整句第一），
        // 短输入（`dee` / `woxiangdoa`）先让拼音整句（的饿 / 我想的哦啊），它排在后面当附加候选
        // —— 也不占那两条整句名额（见 [`trim_sentence_alternates`]），反引号轮换靠它留在列表里。
        if let Some((candidate, weight, _score)) = mixed {
            let order = if candidate.syllables.len() >= ALTERNATE_MIN_SYLLABLES {
                1
            } else {
                SENTENCE_CANDIDATES + 2
            };
            let rank = (
                keys.chars().filter(|c| *c != '\'').count(),
                0,
                true,
                true,
                0,
                weight * sentence_weight_boost(&candidate.text),
                order,
            );
            push_sentence(&mut pool, candidate, rank);
        }
        // 英文候选按英文词频 ×(1+用户次数) 一起排。结构键借用整段读法（敲的字母是同一串），
        // 否则英文词凭「没有简拼 / 末音节必然完整」天然压过同覆盖的中文简拼读法（`mp` 的 MP 压 门票）。
        let reading_structure = segmentations.first().map_or((0, false), |segmentation| {
            let patterns = segmentation.patterns();
            (
                abbreviated_count(&patterns),
                segmentation
                    .syllables
                    .last()
                    .is_some_and(|last| last.complete),
            )
        });
        if english {
            // 英文候选按**敲的按键**算结构键：双拼下 `scope` 是展开后的拼音，不是用户敲的
            let full = if self.composition.has_literals() {
                self.composition.typed_letters().0.len()
            } else {
                let keys = self.composition.scope();
                keys.chars().filter(|key| *key != '\'').count()
            };
            let (full, abbreviated, full_last) = if allow_extras {
                (full, reading_structure.0, reading_structure.1)
            } else {
                (full, 0, true)
            };
            self.push_english(&mut pool, unlikely, full, abbreviated, full_last);
        }
        let ranked = rank_pool(pool);
        let weights = pool_weights(&ranked);
        let mut items: Vec<Candidate> =
            ranked.into_iter().map(|(candidate, _)| candidate).collect();
        arrange::arrange_chinese(&mut items, &word_meta, &arrange_context);
        let rank = start.elapsed();
        // 选词模型：把前几条里盖住整段输入的候选按前文重排（没分就记下，停顿后后台算）。
        // 双拼传代表切分展开后的拼音串（完整音节 / 简拼前缀），不要拿方案原始按键碰运气对齐。
        let choice_keys = if self.shuangpin.is_some() && !self.english_mode {
            representative_segmentation(&segmentations)
                .map(choice_keys_for_segmentation)
                .unwrap_or_default()
        } else {
            self.default_choice_keys()
        };
        self.rerank_choices(&mut items, &choice_keys, &display_corrections);
        if let Some(candidate) = boundary_candidate
            && !items.iter().any(|item| item.text == candidate.text)
        {
            let position = items
                .iter()
                .take_while(|item| item.kind == CandidateKind::English)
                .count();
            let slot = position + if has_mixed { 2 } else { 1 };
            items.insert(slot.min(items.len()), candidate);
        }

        // 按头段算时英文尾段不参与拼音候选，显示上跟在切分后面：`wo'xiang'xue'hao'rust`
        let tail = english_tail
            .as_ref()
            .filter(|_| head_wins)
            .map_or(tail, |t| &keys[t.head_len..]);
        let typed_display = if self.composition.has_literals() {
            // 全拼的大写英文字面量：拼音行按敲的样子显示，候选只按小写拼音匹配。
            Some(self.composition.typed_scope())
        } else {
            self.composition.has_shifted().then(|| {
                // 双键拼音 Shift 敲的大写辅助码：匹配按小写算，拼音行仍按敲的样子显示。
                join_marked_typed(
                    &self.composition.typed_scope(),
                    display_segmentations.as_deref().unwrap_or(&segmentations),
                    tail,
                )
            })
        };
        Ok(Query {
            segmentations,
            display_segmentations,
            candidates: CandidateList { items },
            weights,
            tail: tail.to_owned(),
            text: self.composition.display_text(),
            cursor: self.composition.display_cursor(),
            rest,
            typed_display,
            expanded_pinyin: false,
            selected: String::new(),
            correction: None,
            display_correction,
            timings: Timings {
                parse,
                lookup,
                rank,
            },
        })
    }

    /// 表达式模式（`v` 开头）：不解析拼音，候选是算式结果 / 中文数字，再加上整段是英文词的情况（`very`）。
    /// preedit 原样显示输入。
    pub(super) fn query_expression(&self, scope: &str, rest: String, start: Instant) -> Query {
        // 表达式计算面板（Tab 进来的）：只给结果那一条候选，拼音行显示算式本身（去掉 `v` 前缀）。
        // 算式空着显示 `0`，算错 / 溢出就是没有候选。
        if self.calculator {
            let body = scope
                .strip_prefix(shortcut::EXPRESSION_PREFIX)
                .unwrap_or(scope);
            return Query {
                segmentations: Vec::new(),
                display_segmentations: None,
                candidates: CandidateList {
                    items: shortcut::result_candidates(body),
                },
                weights: HashMap::new(),
                tail: String::new(),
                // 拼音行显示算式本身：`typed_display` 是它，`text` / `cursor` 也跟着去掉 `v` 那一个字节，
                // 光标位置才对得上（`segments_cursor` 是数 `text` 里的字符）。
                text: body.to_owned(),
                cursor: self.composition.cursor().saturating_sub(1),
                rest,
                typed_display: Some(body.to_owned()),
                expanded_pinyin: false,
                selected: String::new(),
                correction: None,
                display_correction: None,
                timings: Timings {
                    parse: Duration::ZERO,
                    lookup: Duration::ZERO,
                    rank: start.elapsed(),
                },
            };
        }
        let body = scope
            .strip_prefix(shortcut::EXPRESSION_PREFIX)
            .unwrap_or(scope);
        let time_kind = if let Some(table) = &self.shape {
            if table.pinyin_v_mode_shortcuts() {
                shortcut::TimeShortcut::from_pinyin(body)
            } else {
                shape_time_kind(table, body)
            }
        } else {
            shortcut::TimeShortcut::from_pinyin(body)
        };
        let mut items = shortcut::v_mode_candidates_of(
            scope,
            time_kind,
            &jiff::Zoned::now(),
            self.v_mode_time_seconds,
        );
        let name_plate = self.shape.as_ref().is_none_or(|table| table.name_plate());
        let mut name_plate_hit = false;
        if name_plate {
            if let Some(body) = name_query(scope) {
                items.extend(self.name_candidates(body));
                name_plate_hit = true;
            } else if let Some(query) = plate_query(scope) {
                items.extend(self.plate_candidates(query));
                name_plate_hit = true;
            }
        }
        if !name_plate_hit
            && let Some(word) = self.english.as_ref().and_then(|english| english.get(scope))
        {
            items.push(Candidate {
                text: word.to_owned(),
                display: None,
                kind: CandidateKind::English,
                syllables: Vec::new(),
                reading: None,
                auxiliary: None,
                auxiliary_typed: None,
                syllable_correction: None,
            });
        }
        // 脚本注册的 V 模式候选：前缀完全相等才出，排在内置候选之后。
        if let Some(candidates) = self.script_v_mode.candidates(body) {
            for entry in candidates {
                if items.iter().any(|candidate| candidate.text == entry.text) {
                    continue;
                }
                items.push(Candidate {
                    text: entry.text.clone(),
                    display: entry.display.clone(),
                    kind: CandidateKind::Shortcut,
                    syllables: Vec::new(),
                    reading: None,
                    auxiliary: None,
                    auxiliary_typed: None,
                    syllable_correction: None,
                });
            }
        }
        Query {
            segmentations: Vec::new(),
            display_segmentations: None,
            candidates: CandidateList { items },
            weights: HashMap::new(),
            tail: scope.to_owned(),
            text: self.composition.display_text(),
            cursor: self.composition.display_cursor(),
            rest,
            typed_display: None,
            expanded_pinyin: false,
            selected: String::new(),
            correction: None,
            display_correction: None,
            timings: Timings {
                parse: Duration::ZERO,
                lookup: Duration::ZERO,
                rank: start.elapsed(),
            },
        }
    }

    /// 英文直输段：唯一候选就是原文（`no-way`），空格 / 回车都上屏它；preedit 原样显示。
    pub(super) fn query_raw(&self, scope: &str, rest: String, start: Instant) -> Query {
        let items = vec![Candidate {
            text: scope.to_owned(),
            display: None,
            kind: CandidateKind::English,
            syllables: Vec::new(),
            reading: None,
            auxiliary: None,
            auxiliary_typed: None,
            syllable_correction: None,
        }];
        Query {
            segmentations: Vec::new(),
            display_segmentations: None,
            candidates: CandidateList { items },
            weights: HashMap::new(),
            tail: scope.to_owned(),
            text: self.composition.display_text(),
            cursor: self.composition.display_cursor(),
            rest,
            typed_display: None,
            expanded_pinyin: false,
            selected: String::new(),
            correction: None,
            display_correction: None,
            timings: Timings {
                parse: Duration::ZERO,
                lookup: Duration::ZERO,
                rank: start.elapsed(),
            },
        }
    }

    /// 英文模式：敲的字母原样显示，候选是英文词表的精确词与前缀补全（见 [`english::suggest`]，**不做拼错纠正**），
    /// 词表没装就没有候选。
    pub(super) fn query_english(&self, scope: &str, rest: String, start: Instant) -> Query {
        let mut items: Vec<Candidate> = english::suggest(
            &self.english_lists(),
            scope,
            |text| self.learner.weight(text),
            ENGLISH_MODE_CANDIDATES,
        )
        .into_iter()
        .map(|text| Candidate {
            text,
            display: None,
            kind: CandidateKind::English,
            syllables: Vec::new(),
            reading: None,
            auxiliary: None,
            auxiliary_typed: None,
            syllable_correction: None,
        })
        .collect();
        let keys = self.default_choice_keys();
        self.rerank_choices(&mut items, &keys, &[]);
        Query {
            segmentations: Vec::new(),
            display_segmentations: None,
            candidates: CandidateList { items },
            weights: HashMap::new(),
            tail: scope.to_owned(),
            text: self.composition.display_text(),
            cursor: self.composition.display_cursor(),
            rest,
            typed_display: None,
            expanded_pinyin: false,
            selected: String::new(),
            correction: None,
            display_correction: None,
            timings: Timings {
                parse: Duration::ZERO,
                lookup: Duration::ZERO,
                rank: start.elapsed(),
            },
        }
    }

    /// 整句候选进候选池。没有英文尾段时是整段拼音的转换（[`Self::plain_sentence`]）；
    /// 有英文尾段且英文读法胜出（`head_wins`）时，头段的转换加上那个词（`woxiangxuehaorust` → 我想学好rust），
    /// 整段也能读成拼音的再把拼音读法的整句也放进去；英文读法输了就不出（`diaoyong` 不出 掉Yong）。
    pub(super) fn push_sentences(
        &self,
        pool: &mut Vec<(Candidate, PoolRank)>,
        segmentations: &[Segmentation],
        english_tail: Option<&EnglishTail>,
        head_wins: bool,
    ) {
        // 停键延时没到：这次只出词级候选，壳到点再查一次补上整句
        if self.sentence_delay_pending() {
            return;
        }
        if self.shuangpin.is_some() {
            self.push_shuangpin_sentences(pool, segmentations);
            return;
        }
        let Some(best) = sentence_segmentation(segmentations) else {
            return;
        };
        let scope = self.composition.scope();
        // z 模式是临时拼音：`z` 后面的字母才是读法，结构键别把模式键算进去
        let keys = if self.shape_z_mode() {
            scope.strip_prefix('z').unwrap_or(scope)
        } else {
            scope
        };
        let full = keys.chars().filter(|c| *c != '\'').count();
        // 全键拼音整句照旧给最好一档结构键；双拼整句在 `push_shuangpin_sentences` 里按首要读法算。
        let (abbreviated, full_last) = (0, true);
        // 最后一位是整句名次：整句之间的顺序就是词图 viterbi 按语言模型排出来的顺序，不再让权重重排。
        // 名次从 2 起：中英混合的整句占 1（它切分更贴切，排在拼音读法的整句前面）。
        // 权重按末字是后缀 / 语气词再上调（见 [`sentence_weight_boost`]），与词候选比时更靠前。
        let sentence_rank = |order: usize, text: &str, weight: f64| {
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
        let first_segmentation = |text: &str| {
            parser::segment_with(text, self.use_jian_pin)
                .ok()?
                .into_iter()
                .next()
        };
        match english_tail {
            Some(tail) if head_wins => {
                if let Some((mixed, weight)) = self.mixed_sentence(best, tail) {
                    let rank = sentence_rank(0, &mixed.text, weight);
                    push_sentence(pool, mixed, rank);
                }
                if tail.competes
                    && let Some(full_seg) = first_segmentation(keys)
                {
                    let sentences = self.plain_sentence(pool, &full_seg);
                    for (order, (plain, weight)) in sentences.into_iter().enumerate() {
                        let rank = sentence_rank(order, &plain.text, weight);
                        push_sentence(pool, plain, rank);
                    }
                }
            }
            _ => {
                let sentences = self.plain_sentence(pool, best);
                for (order, (plain, weight)) in sentences.into_iter().enumerate() {
                    let rank = sentence_rank(order, &plain.text, weight);
                    push_sentence(pool, plain, rank);
                }
            }
        }
    }

    /// 整段拼音的整句候选：最优切分至少两个音节、且最优路径不止一个词时才有。
    /// 整段本身就是词库里的词时不重复；有音节没转成字的不算句子。
    /// 接了选词模型且输入够长时给 16 条备选，否则最多 [`SENTENCE_CANDIDATES`] 条；短输入只给第一条。
    pub(super) fn plain_sentence(
        &self,
        pool: &[(Candidate, PoolRank)],
        best: &Segmentation,
    ) -> Vec<(Candidate, f64)> {
        if best.syllables.len() < 2 {
            return Vec::new();
        }
        let syllable_count = best.syllables.len();
        let wanted = if self.has_choice_model() && syllable_count >= ALTERNATE_MIN_SYLLABLES {
            CHOICE_SENTENCE_CANDIDATES
        } else {
            sentence_display_limit(syllable_count)
        };
        let conversions = self.sentence_paths(&best.patterns(), false, wanted);
        let Some(first) = conversions.first() else {
            return Vec::new();
        };
        // 不按原样读的路径（模糊音）不许压过「敲的拼音本身就是一个词」
        if first.altered() {
            let letters = best.joined("");
            let spelled_exactly = pool.iter().any(|(c, _)| {
                c.kind == CandidateKind::Chinese
                    && cloudime_dictionary::syllables_match(&letters, &c.syllables)
            });
            if spelled_exactly {
                return Vec::new();
            }
        }
        if first.has_placeholder() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for (rank, conversion) in conversions.into_iter().enumerate() {
            if out.len() >= wanted {
                break;
            }
            let first = rank == 0;
            if conversion.has_placeholder() {
                if first {
                    return Vec::new();
                }
                continue;
            }
            // 整段本来就是一个词时不出整句；只读了一部分（末尾没打完的音节没算进去）的不插。
            // 备选只收真整句，单个词的后续路径是噪声。
            let kind = if conversion.word_count() >= 2 {
                CandidateKind::Sentence
            } else if first
                && conversion.altered()
                && conversion.syllables.len() == best.syllables.len()
            {
                CandidateKind::Chinese
            } else if first {
                // 首条路径只是一个整词：主词库已有它时按词候选处理即可；但如果它只来自用户
                // 自造词（误学整句），不能因此早退把后面的真整句全部蒸发，交给词级候选保留首位。
                if wanted > 1
                    && self.learner.is_user_word(&conversion.text)
                    && !self.in_non_user_dictionary(&conversion.text, &conversion.syllables)
                {
                    continue;
                }
                return Vec::new();
            } else {
                continue;
            };
            if out
                .iter()
                .any(|(candidate, _): &(Candidate, f64)| candidate.text == conversion.text)
            {
                continue;
            }
            let weight = conversion.weight();
            out.push((
                Candidate {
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
            ));
        }
        out
    }

    /// 跑一次整句转换：主词库 + 用户词（含模糊音写法，命中的按代价扣分），静态语言模型与个人 n-gram 插值。
    pub(super) fn convert_sentence(
        &self,
        patterns: &[cloudime_dictionary::SyllablePattern<'_>],
    ) -> Option<Conversion> {
        self.convert_sentence_with(patterns, false)
    }

    /// 同 [`Self::convert_sentence`]，但不把缺失的按音节字分布记进后台出字队列（只读已有缓存）。
    /// 用于比分、纠错试探与学习复盘等一次查询里会跑很多遍的转换。
    pub(super) fn convert_sentence_cached(
        &self,
        patterns: &[cloudime_dictionary::SyllablePattern<'_>],
    ) -> Option<Conversion> {
        self.convert_sentence_with_cached(patterns, false)
    }

    /// 同 [`Self::convert_sentence`]，`whole` 为真时末尾单字母也读（[`sentence::convert_whole`]），只给比分用。
    /// 接了神经重打分器时取前 [`RESCORE_PATHS`] 条路径，按「路径分 + λ·(神经分 − 静态分)」重排（[`Self::rescore_paths`]）：
    /// 返回重排后的第一条，并带上模型系数（见 `Conversion::neural_factor`）；只有一条路径或模型还没给分时原样返回。
    pub(super) fn convert_sentence_with(
        &self,
        patterns: &[cloudime_dictionary::SyllablePattern<'_>],
        whole: bool,
    ) -> Option<Conversion> {
        self.sentence_paths(patterns, whole, 1).into_iter().next()
    }

    /// 同 [`Self::convert_sentence_with`]，但不请求后台补算缺失的按音节字分布。
    pub(super) fn convert_sentence_with_cached(
        &self,
        patterns: &[cloudime_dictionary::SyllablePattern<'_>],
        whole: bool,
    ) -> Option<Conversion> {
        self.sentence_paths_with_rescore(patterns, whole, 1, None, true, false)
            .into_iter()
            .next()
    }

    /// 整句词图的多条路径（重排后按得分降序）。`want` 是要交给选词模型的条数：
    /// 只取第一条时仍按 [`RESCORE_PATHS`] 取几条给神经重打分挑；要 16 条时按 16 条生成。
    pub(super) fn sentence_paths(
        &self,
        patterns: &[cloudime_dictionary::SyllablePattern<'_>],
        whole: bool,
        want: usize,
    ) -> Vec<Conversion> {
        self.sentence_paths_with(patterns, whole, want, None)
    }

    /// 同上，额外带一本本次查询专用的词库（中英混合组句的英文词表：`cpu` → CPU）。
    /// 只给整句词图用，词级候选不查它。
    pub(super) fn sentence_paths_with(
        &self,
        patterns: &[cloudime_dictionary::SyllablePattern<'_>],
        whole: bool,
        want: usize,
        extra: Option<&Dictionary>,
    ) -> Vec<Conversion> {
        self.sentence_paths_with_rescore(patterns, whole, want, extra, true, true)
    }

    /// 同上，`rescore` 为假时只生成词图路径、不调用整句神经重打分：
    /// 双拼多读法组句先合并各读法路径、去重并截断，再统一重打分一次。
    /// `request_compose` 为假时只读已有的按音节字分布缓存，不往后台出字队列里加请求。
    pub(super) fn sentence_paths_with_rescore(
        &self,
        patterns: &[cloudime_dictionary::SyllablePattern<'_>],
        whole: bool,
        want: usize,
        extra: Option<&Dictionary>,
        rescore: bool,
        request_compose: bool,
    ) -> Vec<Conversion> {
        let mut dictionaries = self.all_dictionaries();
        if let Some(extra) = extra {
            dictionaries.insert(0, extra);
        }
        let expanded = self.expand_positions(patterns);
        // 选词模型的按音节字分布：本次没有就先记下，后台算好后重查时再用。
        let table = self.char_table(patterns, request_compose);
        // 混合档：短输入只走知意，不跑整句打分器。
        let use_sentence_scorer = self.sentence_scorer_applies_patterns(patterns);
        let rescored = use_sentence_scorer || table.is_some();
        let k = if want > 1 {
            want
        } else if rescored {
            RESCORE_PATHS
        } else {
            1
        };
        // 带本次查询专用词库（中英混合的英文词）时不走共享缓存：缓存键只有音节模式，
        // 而同一个读法在不同英文大小写档位下文本不同（`cpu` / `CPU` / `Cpu`），
        // 缓存会把上一次的写法带过来 —— 反引号轮换后候选还是小写（2026-11-15 真机）。
        let mut local_cache = extra.is_some().then(sentence::SpanCache::default);
        let mut shared_cache;
        let cache = match &mut local_cache {
            Some(cache) => cache,
            None => {
                shared_cache = self.span_cache.borrow_mut();
                &mut shared_cache
            }
        };
        let mut paths = sentence::convert_paths_with_emission(
            &dictionaries,
            &expanded.positions(),
            whole,
            k,
            &*self.language_model,
            self.personal(),
            |text| self.learner.weight(text),
            |index, syllable| expanded.cost(index, syllable),
            |start, text, syllables| {
                table.as_deref().map_or(0.0, |table| {
                    super::choice::char_emission(table, patterns, start, text, syllables)
                })
            },
            cache,
        );
        // 与最优路径差得太远的不参与：那种差距多半是个人 n-gram 拉开的
        if paths.len() > 1 {
            let floor = paths[0].score - self.neural_margin;
            paths.retain(|p| p.score >= floor);
            if use_sentence_scorer && rescore {
                self.rescore_paths(&mut paths);
            }
        }
        paths
    }

    /// 一个位置的写法：敲的原样、模糊音扩展（配置的模糊音规则），再给每个完整音节补上
    /// **多敲 / 少敲** 一个键仍是合法音节的变体（`gan` → `guan`），按 [`TypoCosts`] 打折进词图。
    /// 中英混合切分里的英文词（`cpu`）不是音节，原样留着，不扩展。
    /// 换位与相邻键替换不在这里补：它们走整段一处编辑的纠错读法（[`Self::correction_readings`]），
    /// 两边都放会重复。多敲 / 少敲是「音节级」的（`meiganxi` 的 `gan` 少一个键就是 `guan`），
    /// 整段编辑那一路反而是切不干净时才试，补不出 没关系。
    ///
    /// 太短（不到 [`correction::MIN_LETTERS`]）或非末尾带简拼 / 残缺音节的切分不加：短串一处
    /// 编辑几乎总能凑出别的词，非末尾的残缺音节本来就不是用户敲的原话。
    pub(super) fn expand_positions(
        &self,
        patterns: &[cloudime_dictionary::SyllablePattern<'_>],
    ) -> Expanded {
        let mut expanded = self.fuzzy.expand(patterns);
        let letters: usize = patterns.iter().map(|p| p.text.len()).sum();
        let inner_abbreviated = patterns
            .iter()
            .take(patterns.len().saturating_sub(1))
            .any(|p| !p.complete);
        if letters < correction::MIN_LETTERS || inner_abbreviated {
            return expanded;
        }
        for (index, pattern) in patterns.iter().enumerate() {
            if !pattern.complete || !parser::is_syllable(pattern.text) {
                continue;
            }
            for (text, kind) in correction::typo::variants(pattern.text) {
                if !matches!(
                    *kind,
                    correction::TypoKind::Extra | correction::TypoKind::Missing
                ) {
                    continue;
                }
                let accepted = self.learner.typo_count(pattern.text, text);
                expanded.push_alternative(
                    index,
                    text,
                    self.typo_costs
                        .typo_cost(*kind, accepted, pattern.text.len()),
                );
            }
        }
        expanded
    }

    /// 中英混杂词按原始按键直接匹配，按 [`Self::all_dictionaries`] 的顺序跨词库去重。
    pub(super) fn lookup_mixed_all(&self, keys: &str) -> Vec<Match<'_>> {
        let mut hits = Vec::new();
        let mut seen: HashSet<&str> = HashSet::new();
        for dictionary in self.all_dictionaries() {
            for hit in dictionary.lookup_mixed(keys) {
                if seen.insert(hit.text) {
                    hits.push(hit);
                }
            }
        }
        hits
    }

    /// 主词库与用户词一起查（每个位置多种写法），按 [`Self::all_dictionaries`] 的顺序跨词库去重。
    /// 每个命中键最多取 `per_key` 条。
    pub(super) fn lookup_all_limited(
        &self,
        positions: &[Vec<cloudime_dictionary::SyllablePattern<'_>>],
        per_key: usize,
    ) -> Vec<Match<'_>> {
        self.lookup_across_dictionaries(positions, false, per_key, usize::MAX)
    }

    /// 只收音节数不超过 `max_syllables` 的词（单个还没打完的音节用）。
    pub(super) fn lookup_all_short(
        &self,
        positions: &[Vec<cloudime_dictionary::SyllablePattern<'_>>],
        per_key: usize,
        max_syllables: usize,
    ) -> Vec<Match<'_>> {
        self.lookup_across_dictionaries(positions, false, per_key, max_syllables)
    }

    /// 只要音节数正好等于位置数的词，主词库与用户词一起查，同样按词库顺序跨词库去重。
    /// 每个命中键最多取 `per_key` 条。
    pub(super) fn lookup_exact_all_limited(
        &self,
        positions: &[Vec<cloudime_dictionary::SyllablePattern<'_>>],
        per_key: usize,
    ) -> Vec<Match<'_>> {
        self.lookup_across_dictionaries(positions, true, per_key, usize::MAX)
    }

    /// 按 [`Self::all_dictionaries`] 的顺序逐本查词，做「跨词库、靠前优先」的过滤：处理第 N 本时，
    /// `text` 在前 N-1 本里命中过的丢掉；**同一本里同一个 `text` 的不同命中照旧全收**，
    /// 留给 [`crate::ranking::rank`] 按名次去重（它按 `text` 保留名次最高的一条）。
    fn lookup_across_dictionaries(
        &self,
        positions: &[Vec<cloudime_dictionary::SyllablePattern<'_>>],
        exact: bool,
        per_key: usize,
        max_syllables: usize,
    ) -> Vec<Match<'_>> {
        let mut hits = Vec::new();
        let mut seen: HashSet<&str> = HashSet::new();
        for dictionary in self.all_dictionaries() {
            let started = Instant::now();
            let found = if exact {
                dictionary.lookup_exact_alt_short(positions, per_key, max_syllables)
            } else {
                dictionary.lookup_pattern_alt_short(positions, per_key, max_syllables)
            };
            tracing::debug!(
                entries = found.len(),
                elapsed_us = started.elapsed().as_micros() as u64,
                exact,
                "词库查询"
            );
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
        hits
    }

    /// 中英混输：整段输入是英文词就加进候选池，拼音不像话时顺带给出前缀补全；按配置档位
    /// 追加拼写纠错（`Off` / `Basic` / `Strong`）。权重是英文词频 ×(1+用户选择次数)。
    ///
    /// 要不要调用由调用方定（`query_reading` 的 `english`：全键拼音读 `[input] mixture_input`、
    /// 双键拼音读 `use_input_scheme.cfg` 的 `mixture_input`）。
    pub(super) fn push_english(
        &self,
        pool: &mut Vec<(Candidate, PoolRank)>,
        unlikely_pinyin: bool,
        full: usize,
        abbreviated: usize,
        full_last: bool,
    ) {
        let lists = self.english_lists();
        if lists.is_empty() {
            return;
        }
        let scope = self.composition.scope();
        if scope.contains('\'') {
            return;
        }
        // 全拼里的大写字母是不进缓冲区的英文字面量：按整段原样（带字面量）去匹配英文词，
        // `Run` / `GitHub` 才能查到 `run` / `github`。字面量的大写位置套回候选文本。
        let typed_scope = self
            .composition
            .has_literals()
            .then(|| self.composition.typed_scope());
        let typed_upper: Vec<bool> = typed_scope
            .as_deref()
            .map(|typed| {
                typed
                    .chars()
                    .filter(|character| *character != '\'')
                    .map(|character| character.is_ascii_uppercase())
                    .collect()
            })
            .unwrap_or_default();
        let text: std::borrow::Cow<'_, str> = match typed_scope.as_deref() {
            Some(typed) => std::borrow::Cow::Owned(
                typed
                    .chars()
                    .filter(|character| *character != '\'')
                    .map(|character| character.to_ascii_lowercase())
                    .collect(),
            ),
            None => std::borrow::Cow::Borrowed(scope),
        };
        let text = text.as_ref();
        // `exact` 为真时整段就是这个词；补全比输入长，排在整段精确词之后
        let case = self.english_case;
        let apply_case = |word: &str| -> String {
            let base = case.apply(word);
            if typed_upper.is_empty() {
                return base;
            }
            let mut chars: Vec<char> = base.chars().collect();
            for (index, upper) in typed_upper.iter().enumerate() {
                if *upper
                    && let Some(character) = chars.get_mut(index)
                    && character.is_ascii_lowercase()
                {
                    *character = character.to_ascii_uppercase();
                }
            }
            chars.into_iter().collect()
        };
        let push =
            |pool: &mut Vec<(Candidate, PoolRank)>, word: &str, frequency: u32, exact: bool| {
                // 反引号轮换的大小写套在展示与上屏文本上；选择次数按这个文本记，查也按它查
                let text = apply_case(word);
                let weight =
                    f64::from(frequency.max(1)) * (1.0 + f64::from(self.learner.weight(&text)));
                pool.push((
                    Candidate {
                        text,
                        display: None,
                        kind: CandidateKind::English,
                        syllables: Vec::new(),
                        reading: None,
                        auxiliary: None,
                        auxiliary_typed: None,
                        syllable_correction: None,
                    },
                    // 结构键借用整段读法；`exact` 为真时整段就是这个词，补全比输入长视作不精确
                    (full, abbreviated, full_last, exact, 0, weight, 0),
                ));
            };
        let push_correction =
            |pool: &mut Vec<(Candidate, PoolRank)>, word: &str, frequency: u32, factor: f64| {
                let text = apply_case(word);
                if pool.iter().any(|(candidate, _)| {
                    candidate.kind == CandidateKind::English
                        && candidate.text.eq_ignore_ascii_case(&text)
                }) {
                    return;
                }
                let weight = f64::from(frequency.max(1))
                    * (1.0 + f64::from(self.learner.weight(&text)))
                    * factor;
                pool.push((
                    Candidate {
                        text,
                        display: None,
                        kind: CandidateKind::English,
                        syllables: Vec::new(),
                        reading: None,
                        auxiliary: None,
                        auxiliary_typed: None,
                        syllable_correction: None,
                    },
                    // 纠错排在精确词与补全之后，与拼音的一处编辑纠错同层
                    (full, abbreviated, full_last, false, 2, weight, 0),
                ));
            };
        let mut exact_hit = false;
        if let Some((word, frequency)) = lists.iter().find_map(|words| {
            words
                .get(text)
                .map(|word| (word.to_owned(), words.frequency(text).unwrap_or(0)))
        }) {
            push(pool, &word, frequency, true);
            exact_hit = true;
        }
        // 英文补全：拼音不像话时（`compa` 切成 co'm'pa），整段多半是在打英文词的前面几个字母，补全紧跟在精确词之后；
        // 个人词表在前，两张表里都有的只出一次。
        if unlikely_pinyin && text.len() >= MIN_COMPLETION_LETTERS {
            let mut budget = ENGLISH_COMPLETIONS;
            for words in &lists {
                for (_code, word, frequency) in words.complete_entries(text, budget) {
                    if pool.iter().any(|(c, _)| {
                        c.kind == CandidateKind::English && c.text.eq_ignore_ascii_case(word)
                    }) {
                        continue;
                    }
                    push(pool, word, frequency, false);
                    budget -= 1;
                    if budget == 0 {
                        break;
                    }
                }
                if budget == 0 {
                    break;
                }
            }
        }
        // 拼写纠错：精确词命中时不纠；基本档只在拼音不像话时查误拼表，强化档不要求拼音不像话。
        if self.english_correction != crate::english::EnglishCorrection::Off && !exact_hit {
            let strong = self.english_correction == crate::english::EnglishCorrection::Strong;
            let use_map = strong || unlikely_pinyin;
            let mut map_hit = false;
            if use_map
                && text.len() >= MIN_TYPO_LETTERS
                && let Some(typos) = &self.typos
            {
                let mut suggestions: Vec<(&str, u32)> = typos
                    .suggestions(text)
                    .iter()
                    .filter_map(|suggestion| {
                        lists.iter().find_map(|words| {
                            words
                                .get(suggestion)
                                .map(|word| (word, words.frequency(suggestion).unwrap_or(0)))
                        })
                    })
                    .collect();
                suggestions.sort_by_key(|(_, frequency)| std::cmp::Reverse(*frequency));
                let mut budget = ENGLISH_CORRECTIONS;
                for (word, frequency) in suggestions {
                    if budget == 0 {
                        break;
                    }
                    let before = pool.len();
                    push_correction(pool, word, frequency, ENGLISH_TYPO_FACTOR);
                    if pool.len() != before {
                        budget -= 1;
                        map_hit = true;
                    }
                }
            }
            if strong
                && !map_hit
                && (MIN_EDIT_CORRECTION_LETTERS..=MAX_EDIT_CORRECTION_LETTERS).contains(&text.len())
            {
                let mut budget = ENGLISH_CORRECTIONS;
                for (edit, variant) in crate::correction::variants(text) {
                    if budget == 0 {
                        break;
                    }
                    let Some((word, frequency)) = lists.iter().find_map(|words| {
                        words
                            .get(&variant)
                            .map(|word| (word, words.frequency(&variant).unwrap_or(0)))
                    }) else {
                        continue;
                    };
                    let before = pool.len();
                    push_correction(pool, word, frequency, crate::correction::discount(&edit));
                    if pool.len() != before {
                        budget -= 1;
                    }
                }
            }
        }
    }

    /// 拼音切不动、只有一条中英混合整句时的查询结果（`GitHub上下载`）：
    /// 候选只有这一条，拼音行按原样显示。
    fn mixed_only_query(
        &self,
        candidate: Candidate,
        weight: f64,
        keys: &str,
        rest: String,
        start: Instant,
    ) -> Query {
        let mut weights = HashMap::new();
        weights.insert(candidate.text.clone(), weight);
        Query {
            segmentations: Vec::new(),
            display_segmentations: None,
            candidates: CandidateList {
                items: vec![candidate],
            },
            weights,
            tail: keys.to_owned(),
            text: self.composition.display_text(),
            cursor: self.composition.display_cursor(),
            rest,
            typed_display: self
                .composition
                .has_literals()
                .then(|| self.composition.typed_scope()),
            expanded_pinyin: false,
            selected: String::new(),
            correction: None,
            display_correction: None,
            timings: Timings {
                parse: start.elapsed(),
                lookup: Duration::ZERO,
                rank: Duration::ZERO,
            },
        }
    }

    /// 「拼音这边一个候选都出不来」时的兜底查询：按**整段英文词 + 前缀补全 + 配置档位的纠错**
    /// 出候选，拼音行留原样的按键（`tail`），没有切分。候选为空由调用方决定报不报错。
    pub(super) fn english_only_query(&self, keys: &str, rest: String, start: Instant) -> Query {
        let mut pool: Vec<(Candidate, PoolRank)> = Vec::new();
        let full = if self.composition.has_literals() {
            self.composition.typed_letters().0.len()
        } else {
            keys.chars().filter(|c| *c != '\'').count()
        };
        self.push_english(&mut pool, true, full, 0, false);
        let ranked = rank_pool(pool);
        let weights = pool_weights(&ranked);
        let items: Vec<Candidate> = ranked.into_iter().map(|(candidate, _)| candidate).collect();
        Query {
            segmentations: Vec::new(),
            display_segmentations: None,
            candidates: CandidateList { items },
            weights,
            tail: keys.to_owned(),
            text: self.composition.typed_text(),
            cursor: self.composition.display_cursor(),
            rest,
            typed_display: self
                .composition
                .has_literals()
                .then(|| self.composition.typed_scope()),
            expanded_pinyin: false,
            selected: String::new(),
            correction: None,
            display_correction: None,
            timings: Timings {
                parse: start.elapsed(),
                lookup: Duration::ZERO,
                rank: Duration::ZERO,
            },
        }
    }
}

/// 整句末字是常见的词尾后缀 / 语气词时，候选权重上调 200%（×3）。
///
/// 这些字当单字出现时词频很低（`子` 基本只做构词成分），以它们收尾的整句在「词频几何平均」上吃亏，
/// 容易被同音的实词（`字` / `自`）挤下去。整句的先后本来就由词图名次决定（`PoolRank::sentence_order`），
/// 这一档只在跟词候选比权重时把整句抬高，不改变整句之间的顺序。
pub(super) fn sentence_weight_boost(text: &str) -> f64 {
    let trailing = text
        .chars()
        .last()
        .is_some_and(|last| TRAILING_PARTICLES.contains(&last));
    if trailing {
        SENTENCE_TRAILING_BOOST
    } else {
        1.0
    }
}

/// 词尾后缀 / 语气词：出现在整句末字时给权重加成。
const TRAILING_PARTICLES: [char; 14] = [
    '子', '儿', '们', '的', '了', '着', '过', '吧', '呢', '啊', '吗', '嘛', '呀', '啦',
];

/// 整句末字是后缀 / 语气词时的权重倍数（上调 200%）。
const SENTENCE_TRAILING_BOOST: f64 = 3.0;

/// 拼音读法「出问题的那一格」：在去掉分隔符后的字节偏移，以及它是怎么坏的——
/// `None` = 切不动留下的尾巴（这批字母压根不是拼音），`Some(len)` = 中间没打完的音节有多长。
/// 中英混合只在英文词正好盖住这里时才收（见 `Engine::mixed_candidate`）。
fn mixed_anchor(
    parsed: &Result<(Vec<Segmentation>, &str), ParseError>,
) -> Option<(usize, Option<usize>)> {
    let (segments, tail) = parsed.as_ref().ok()?;
    if !tail.is_empty() {
        let consumed: usize = segments.first().map_or(0, |segmentation| {
            segmentation
                .syllables
                .iter()
                .map(|syllable| syllable.text.len())
                .sum()
        });
        return Some((consumed, None));
    }
    let best = segments.first()?;
    let mut offset = 0;
    for syllable in &best.syllables[..best.syllables.len().saturating_sub(1)] {
        if !syllable.complete {
            return Some((offset, Some(syllable.text.len())));
        }
        offset += syllable.text.len();
    }
    None
}

/// 候选池里一条的排序键：与 [`ranking::rank`] 同序——覆盖字母 → 非末尾简拼数 → 末音节完整 →
/// 命中精确 → 读法层级 → **整句名次** → 权重。候选池把词、整句、英文放在一起比，结构键必须带过来，
/// 否则最后一步的权重排序又会让高频单字霸屏。
///
/// 最后那个「整句名次」只在两条都是整句时参与比较（词候选恒为 0）：整句的顺序是词图 viterbi 按语言模型
/// 算出来的，不能再被「词频几何平均」重排一遍 —— `我这样字`（权重 49 万）压过 `我这样子`（27 万）
/// 就是这么来的，模型给前者的路径分比后者低 20 nat。
type PoolRank = (usize, usize, bool, bool, u8, f64, usize);

/// 候选池按结构键与权重排，同文本只留名次最高的那条；返回「候选 + 它的排名权重」
/// （权重给平台层看 Core 的排序依据，见 [`Query::weights`]）。
fn rank_pool(mut pool: Vec<(Candidate, PoolRank)>) -> Vec<(Candidate, f64)> {
    pool.sort_by(|a, b| {
        b.1.0
            .cmp(&a.1.0)
            .then_with(|| a.1.1.cmp(&b.1.1))
            .then_with(|| b.1.2.cmp(&a.1.2))
            .then_with(|| b.1.3.cmp(&a.1.3))
            .then_with(|| a.1.4.cmp(&b.1.4))
            .then_with(|| {
                // 两条都是整句时按词图的路径名次，别的组合（含和词候选比）交给权重
                if a.1.6 > 0 && b.1.6 > 0 {
                    a.1.6.cmp(&b.1.6)
                } else {
                    std::cmp::Ordering::Equal
                }
            })
            .then_with(|| {
                b.1.5
                    .partial_cmp(&a.1.5)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| a.0.text.cmp(&b.0.text))
    });
    let mut seen: HashSet<String> = HashSet::with_capacity(pool.len());
    pool.into_iter()
        .filter(|(candidate, _)| seen.insert(candidate.text.clone()))
        .map(|(candidate, rank)| (candidate, rank.5))
        .collect()
}

/// 逐字输入模式只留「一个汉字、一个音节」的候选；没有单字候选时退回原列表，避免死路。
/// 正常候选池里本来就有输入前缀的单字（`yun'duo` 会有 `云`），这里只做筛选，不改排序。
fn keep_single_characters(items: &mut Vec<Candidate>, first: Option<(&str, bool)>) {
    let Some((first_text, complete)) = first else {
        return;
    };
    let matches_first = |candidate: &Candidate| {
        candidate.kind == CandidateKind::Chinese
            && candidate.text.chars().count() == 1
            && candidate.syllables.len() == 1
            && candidate.syllables.first().is_some_and(|syllable| {
                cloudime_dictionary::matches_syllable(first_text, syllable, complete)
            })
    };
    if !items.iter().any(&matches_first) {
        return;
    }
    items.retain(&matches_first);
}

/// 按音节长度递减的前台展示整句上限：
/// - 1–2 音节：最多 1 条（词级候选优先）；
/// - 3–4 音节：最多 3 条（补齐 3 音节常见短语的第二、三条整句）；
/// - 5 音节及以上：最多 2 条（少挤占首屏，同时保留长句价值最高的次优整句）。
pub(super) fn sentence_display_limit(syllables: usize) -> usize {
    match syllables {
        0..=2 => 1,
        3..=4 => 3,
        _ => 2,
    }
}

/// 选词模型重排完只留上限条整句：交给模型的备选多半只差一两个字，全显示会把第一页的词挤走。
/// 中英混合整句（文本里有 ASCII 字母）不占这个名额：它是「敲的这段字母正好是个英文词」，
/// 与只差一两个字的拼音备选不是一类，反引号轮换也要它留在列表里。
fn trim_sentence_alternates(items: &mut Vec<Candidate>, syllables: usize) {
    let limit = if syllables == 0 {
        SENTENCE_CANDIDATES
    } else {
        sentence_display_limit(syllables)
    };
    let mut kept = 0;
    items.retain(|candidate| {
        if candidate.kind != CandidateKind::Sentence {
            return true;
        }
        if candidate.text.chars().any(|c| c.is_ascii_alphabetic()) {
            return true;
        }
        kept += 1;
        kept <= limit
    });
}

/// 候选池里的排名权重按文本记一份（给平台层看 Core 的排序依据）。
fn pool_weights(ranked: &[(Candidate, f64)]) -> HashMap<String, f64> {
    ranked
        .iter()
        .map(|(candidate, weight)| (candidate.text.clone(), *weight))
        .collect()
}

/// 整句候选进池：词级候选里已有同文本同读音的不重复插；同文本不同读音的去掉词级那条，整句顶上。
fn push_sentence(pool: &mut Vec<(Candidate, PoolRank)>, candidate: Candidate, rank: PoolRank) {
    if let Some(index) = pool.iter().position(|(c, _)| c.text == candidate.text) {
        if pool[index].0.syllables == candidate.syllables {
            return;
        }
        pool.remove(index);
    }
    pool.push((candidate, rank));
}

/// 双拼多种读法里选代表切分：`segmentations` 已由 `rank_reading_segmentations` 排好
/// （完整双拼读法在前，简拼 / 混合读法按静态词库分排序），取第一个即可。
/// 神经重打分和双拼送选词模型的拼音串都按它来，避免简拼候选的频率反过来改写完整读法的结果。
fn representative_segmentation(segmentations: &[Segmentation]) -> Option<&Segmentation> {
    segmentations.first()
}

/// 全键拼音的整句切分：至少两个音节才能出整句；在能出整句的切分里按结构完整度选。
fn sentence_segmentation(segmentations: &[Segmentation]) -> Option<&Segmentation> {
    let (index, _) = segmentations
        .iter()
        .enumerate()
        .filter(|(_, segmentation)| segmentation.syllables.len() >= 2)
        .min_by_key(|(index, segmentation)| {
            let (abbreviated, full_last) = sentence_structure(segmentation);
            (abbreviated, !full_last, *index)
        })?;
    segmentations.get(index)
}

/// 双拼整句候选的结构键：实际非末尾简拼数、末音节是否完整。
fn sentence_structure(segmentation: &Segmentation) -> (usize, bool) {
    let patterns = segmentation.patterns();
    (
        abbreviated_count(&patterns),
        segmentation
            .syllables
            .last()
            .is_some_and(|syllable| syllable.complete),
    )
}

/// 双拼送选词模型的字符串：把切分里的音节文本连起来（完整音节是完整拼音，简拼是前缀 / 声母）。
fn choice_keys_for_segmentation(segmentation: &Segmentation) -> String {
    segmentation
        .syllables
        .iter()
        .map(|syllable| syllable.text.as_str())
        .collect()
}

/// 一个切分的查询模式；最后一个音节即使打完了也可能还没打完（`xia` 是 `xiang` 的前缀），按前缀查。
fn reading_positions(segmentation: &Segmentation) -> Vec<cloudime_dictionary::SyllablePattern<'_>> {
    let mut patterns = segmentation.patterns();
    let count = patterns.len();
    if count == 0 {
        return patterns;
    }
    let last = &segmentation.syllables[count - 1];
    if last.complete && parser::is_syllable_prefix(&last.text) {
        patterns[count - 1].complete = false;
    }
    patterns
}

/// 切分里非末尾的简拼音节数（`kai f a` 是 1，`kai fa` 是 0）：非末尾的残缺音节越多越不像
/// 用户敲的原话，排序时少者优先（见 [`crate::ranking::Scored::abbreviated`]）。
fn abbreviated_count(patterns: &[cloudime_dictionary::SyllablePattern<'_>]) -> usize {
    patterns
        .iter()
        .rev()
        .skip(1)
        .filter(|p| !p.complete)
        .count()
}

/// 词库命中的中文候选。
fn chinese_candidate(item: &Scored<'_>) -> Candidate {
    Candidate {
        text: item.hit.text.to_owned(),
        display: None,
        kind: CandidateKind::Chinese,
        syllables: item.hit.syllables().map(str::to_owned).collect(),
        reading: None,
        auxiliary: None,
        auxiliary_typed: None,
        syllable_correction: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(text: &str, kind: CandidateKind) -> Candidate {
        Candidate {
            text: text.to_owned(),
            display: None,
            kind,
            syllables: Vec::new(),
            reading: None,
            auxiliary: None,
            auxiliary_typed: None,
            syllable_correction: None,
        }
    }

    /// 双拼排序后的代表切分直接取第一个；全键拼音的整句切分仍走结构键。
    #[test]
    fn ranked_segmentations_pick_the_first_representative() {
        use crate::parser::Syllable;

        let full = Segmentation {
            syllables: vec![Syllable::complete("ni"), Syllable::complete("hao")],
        };
        let abbreviated = Segmentation {
            syllables: vec![Syllable::initial("n"), Syllable::complete("hao")],
        };
        let ranked = vec![full.clone(), abbreviated.clone()];
        assert_eq!(
            representative_segmentation(&ranked),
            Some(&full),
            "排好序后取第一个读法"
        );

        let one_syllable = Segmentation {
            syllables: vec![Syllable::complete("nang")],
        };
        assert_eq!(sentence_segmentation(&[one_syllable]), None);
        assert_eq!(
            sentence_segmentation(&[abbreviated.clone(), full.clone()]),
            Some(&full),
            "全键拼音仍按结构键选完整读法"
        );
    }

    /// 简拼整句按实际结构键计：非末尾简拼数、末音节是否完整。
    #[test]
    fn sentence_structure_reports_abbreviations_and_last_completeness() {
        use crate::parser::Syllable;

        let full = Segmentation {
            syllables: vec![Syllable::complete("ni"), Syllable::complete("hao")],
        };
        assert_eq!(sentence_structure(&full), (0, true));

        let abbreviated = Segmentation {
            syllables: vec![Syllable::initial("n"), Syllable::complete("hao")],
        };
        assert_eq!(sentence_structure(&abbreviated), (1, true));

        let trailing_partial = Segmentation {
            syllables: vec![Syllable::complete("ni"), Syllable::initial("h")],
        };
        assert_eq!(sentence_structure(&trailing_partial), (0, false));
    }

    /// 整句末字是后缀 / 语气词时权重上调 200%（×3），其它不变。
    #[test]
    fn sentence_ending_in_a_particle_gets_weight_boost() {
        assert_eq!(sentence_weight_boost("就是这样子"), 3.0);
        assert_eq!(sentence_weight_boost("我们"), 3.0);
        assert_eq!(sentence_weight_boost("好吧"), 3.0);
        assert_eq!(sentence_weight_boost("就是这样字"), 1.0);
        assert_eq!(sentence_weight_boost("这样"), 1.0);
        assert_eq!(sentence_weight_boost(""), 1.0);
    }

    /// 上调后的权重参与「整句 vs 词」的比较：末字是后缀的整句能压过权重高一截的词。
    #[test]
    fn boosted_sentence_outranks_a_heavier_word() {
        let rank = 100usize;
        let pool = vec![
            (
                candidate("就是这样", CandidateKind::Chinese),
                (rank, 0, true, true, 0, 400_000.0, 0),
            ),
            (
                candidate("就是这样子", CandidateKind::Sentence),
                (
                    rank,
                    0,
                    true,
                    true,
                    0,
                    200_000.0 * sentence_weight_boost("就是这样子"),
                    1,
                ),
            ),
        ];
        let ranked = rank_pool(pool);
        let texts: Vec<&str> = ranked.iter().map(|(c, _)| c.text.as_str()).collect();
        assert_eq!(texts, ["就是这样子", "就是这样"]);
    }

    /// 整句候选之间的先后由词图名次决定，不能被「词频几何平均」的权重翻掉：
    /// `就是这样子`（路径分远高、词频几何平均低）曾经排在 `就是这样字` 后面。
    #[test]
    fn sentence_candidates_keep_their_path_order() {
        let rank = 100usize;
        let pool = vec![
            (
                candidate("就是这样字", CandidateKind::Sentence),
                (rank, 0, true, true, 0, 490_000.0, 3),
            ),
            (
                candidate("就是这样子", CandidateKind::Sentence),
                (rank, 0, true, true, 0, 270_000.0, 1),
            ),
            (
                candidate("就是这样自", CandidateKind::Sentence),
                (rank, 0, true, true, 0, 486_000.0, 2),
            ),
        ];
        let ranked = rank_pool(pool);
        let texts: Vec<&str> = ranked.iter().map(|(c, _)| c.text.as_str()).collect();
        assert_eq!(texts, ["就是这样子", "就是这样自", "就是这样字"]);
    }

    /// 整句与词候选之间仍按权重比（整句名次只影响整句和整句）。
    #[test]
    fn sentence_and_word_still_compare_by_weight() {
        let rank = 100usize;
        let pool = vec![
            (
                candidate("就是这样", CandidateKind::Chinese),
                (rank, 0, true, true, 0, 300_000.0, 0),
            ),
            (
                candidate("就是这样子", CandidateKind::Sentence),
                (rank, 0, true, true, 0, 270_000.0, 1),
            ),
        ];
        let ranked = rank_pool(pool);
        let texts: Vec<&str> = ranked.iter().map(|(c, _)| c.text.as_str()).collect();
        assert_eq!(texts, ["就是这样", "就是这样子"]);
    }
}
