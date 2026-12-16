//! 双键拼音：键位表与解码器。
//!
//! 表由外部给（方案文件在 `cloudime-platform` 里读，这里不碰 IO）；规范见
//! `docs/design/input-schemes.md`。
//!
//! 解码器干的事：把「两键一个音节」的按键串还原成完整拼音 —— `ypdo` → `yun'duo`。
//! 同键多义（`t` = `ve`/`ue`）两端都试，所以一次可能给出几种串（封顶 [`MAX_ALTERNATIVES`]）。

use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};

use crate::parser::Segmentation;

/// 一次组句最多给几个候选串。
pub const MAX_ALTERNATIVES: usize = 9;

/// 开了简拼时最多给几个读法（含完整双拼、全简拼、混合简拼）。
pub const MAX_ABBREVIATION_ALTERNATIVES: usize = 32;

/// 一个音节最多几位的辅助码。
pub const MAX_AUXILIARY: usize = 4;

/// 单字母声母：键位表里没写声母的键，是这些字母时按字母本身当声母（`zh`/`ch`/`sh` 由表里给）。
const SINGLE_INITIALS: &str = "bpmfdtnlgkhjqxrzcsyw";

/// 一个键的映射：声母与韵母分开收（同一个键按位置分别当声母与韵母）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeyMapping {
    /// 声母（`zh` / `ch` / `sh`）；通常为空。
    pub initials: Vec<String>,

    /// 韵母，按方案文件里的顺序。
    pub finals: Vec<String>,
}

/// 双键拼音键位表。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table {
    /// 零声母：`[Shengmu]` 里写的「两键 → 零声母韵母」（键已归一成小写）。
    /// 例：`('a','a') → a`、`('a','y') → ang`。没写的两键组合就不出零声母。
    pub zero_initials: BTreeMap<(char, char), String>,

    /// 键 → 声母 / 韵母。
    pub remapping: BTreeMap<char, KeyMapping>,

    /// 物理键互换（`(y, z)` = y 与 z 互换）。
    pub exchange: Vec<(char, char)>,

    /// 这个方案开不开辅助码（`[Auxiliary] UsingAuxiliaryCodes`）：开了才把大写字母当辅助码。
    /// 辅助码**逐字对应**（每个字一位、最多 [`MAX_AUXILIARY`] 位），没有「位置」可选。
    pub auxiliary: bool,
}

impl Table {
    /// `Remapping` 里有没有用到 `;` —— 有才把它当拼音键吃进组句（微软 / 搜狗的 `ing`）。
    pub fn uses_semicolon(&self) -> bool {
        self.remapping.contains_key(&';')
    }
}

/// 解出来的一个音节。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Syllable {
    /// 完整拼音（如 `yun`）；`partial` 为真时这里是**声母**（简拼，如 `y`），按前缀查。
    pub pinyin: String,

    /// 辅助码（大写，可能空着）。
    pub auxiliary: String,

    /// 这个音节是**简拼**：只敲了声母（用户在 `'` 分词后一个键就打完了）。查词按前缀匹配。
    pub partial: bool,

    /// 双拼简拼的声母精确匹配（`pinyin` 是完整声母；`z` 不匹配 `zh...`）。
    pub initial: bool,

    /// 双拼零声母简拼组：非空时只匹配这些完整音节。
    pub allowed: Vec<String>,
}

/// 一种解法：整串音节。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expansion {
    /// 按顺序解出来的音节。
    pub syllables: Vec<Syllable>,

    /// 每个音节在按键串里占几个键（含紧跟的辅助码；`'` 不算）：简拼 1 键、完整音节 2 键。
    pub key_lens: Vec<u8>,

    /// 尾巴上没解完的按键（还在打的那半个音节），原样带着。
    pub trailing: String,

    /// 尾巴上那半个音节后面紧跟的辅助码（大写，可能空着）：键上没有声母的（`a` / `o` / `u` 这些
    /// 零声母韵母的键）凑不出简拼，第一键又定不下读法，就只能这么记。
    /// 例：`aH` → `trailing = "a"`、`trailing_auxiliary = "H"`（读法由 [`Table::segmentations`] 凑）。
    pub trailing_auxiliary: String,
}

impl Expansion {
    /// 拼回完整拼音串：音节之间用 `'` 隔开（现有 parser 把 `'` 当硬边界，正好锁住分词）；
    /// 没解完的尾巴原样接在后面，parser 会把它当「半个音节」。
    pub fn to_pinyin(&self) -> String {
        let mut text = String::new();
        for syllable in &self.syllables {
            if !text.is_empty() {
                text.push('\'');
            }
            text.push_str(&syllable.pinyin);
        }
        text.push_str(&self.trailing);
        text
    }
}

impl Table {
    /// 按下这些键能解出哪些串：`'` 强制分词；**开了辅助码时大小写有意义** —— 小写字母是拼音键、
    /// 大写字母是辅助码（最多 [`MAX_AUXILIARY`] 位）：跟在**完整音节**后面，或者跟在**半音节**后面 ——
    /// 后者按简拼记下来、敲完还能接着打下一段，键上没有声母（`a` / `o` 这类零声母韵母的键）时只能
    /// 当末尾那半个音节；没有音节可挂的落单大写、码超过 4 位解不出来。
    /// 解不出来（半截音节、键位表里没有的键、大小写混用）就是空表 —— 调用方按原样放行。
    ///
    /// 开了辅助码、且**第一个键是大写**（Caps Lock / Shift 卡着）时先过 [`Self::lowered_leading_key`]，
    /// 不然整段都解不出来。
    pub fn expand(&self, keys: &str) -> Vec<Expansion> {
        let keys: Vec<char> = keys.chars().map(|key| self.exchange_key(key)).collect();
        let mut out = Vec::new();
        self.walk(&keys, 0, Vec::new(), &mut out);
        for expansion in &mut out {
            expansion.key_lens = expansion
                .syllables
                .iter()
                .map(|syllable| {
                    (if syllable.partial { 1 } else { 2 })
                        + syllable.auxiliary.chars().count() as u8
                })
                .collect();
        }
        out
    }

    /// 开了简拼时的解码：完整双拼照旧，另外认单键简拼（按方案声母精确匹配 / 零声母组），
    /// 给出全简拼、首字全码 + 后续声母、前面声母 + 后续全码和任意混合的读法。
    /// `abbreviations` 为假时等同 [`Self::expand`]。
    pub fn expand_with_abbreviations(&self, keys: &str, abbreviations: bool) -> Vec<Expansion> {
        if !abbreviations {
            return self.expand(keys);
        }
        let chars: Vec<char> = keys.chars().map(|key| self.exchange_key(key)).collect();
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let strict = self.expand(keys);
        let needs_fallback = strict.is_empty();
        for expansion in strict {
            push_unique_expansion(&mut out, &mut seen, expansion);
        }
        let mut current = Vec::new();
        let mut lens = Vec::new();
        // 严格两键一音节整串解不出来时（中间有一对拼不成合法音节），先把「这一键当简拼、
        // 下一键重新当声母」的 fallback 解析放进读法池；它占的槽比普通混合读法靠前，不会被 32 条上限挤掉。
        if needs_fallback {
            self.walk_fallback(&chars, 0, &mut current, &mut lens, &mut out, &mut seen);
            current.clear();
            lens.clear();
        }
        self.walk_first_complete(&chars, 0, &mut current, &mut lens, &mut out, &mut seen);
        current.clear();
        lens.clear();
        self.walk_leading_initials(&chars, 0, &mut current, &mut lens, &mut out, &mut seen);
        current.clear();
        lens.clear();
        self.walk_all_initials(&chars, 0, &mut current, &mut lens, &mut out, &mut seen);
        current.clear();
        lens.clear();
        self.walk_mixed(&chars, 0, &mut current, &mut lens, &mut out, &mut seen);
        out
    }

    fn skip_apostrophes(keys: &[char], mut index: usize) -> usize {
        while keys.get(index) == Some(&'\'') {
            index += 1;
        }
        index
    }

    fn complete_steps(&self, keys: &[char], index: usize) -> Vec<(Syllable, usize, u8)> {
        let (Some(&raw_first), Some(&raw_second)) = (keys.get(index), keys.get(index + 1)) else {
            return Vec::new();
        };
        if raw_first == '\'' || raw_second == '\'' {
            return Vec::new();
        }
        if self.auxiliary && (raw_first.is_ascii_uppercase() || raw_second.is_ascii_uppercase()) {
            return Vec::new();
        }
        let pinyins = self.syllable(raw_first, raw_second);
        if pinyins.is_empty() {
            return Vec::new();
        }
        let auxiliary = self.auxiliary_run(keys, index + 2);
        let next = index + 2 + auxiliary.chars().count();
        let consumed = (next - index) as u8;
        pinyins
            .into_iter()
            .map(|pinyin| {
                (
                    Syllable {
                        pinyin,
                        auxiliary: auxiliary.clone(),
                        partial: false,
                        initial: false,
                        allowed: Vec::new(),
                    },
                    next,
                    consumed,
                )
            })
            .collect()
    }

    fn abbreviation_steps(&self, keys: &[char], index: usize) -> Vec<(Syllable, usize, u8)> {
        let Some(&raw) = keys.get(index) else {
            return Vec::new();
        };
        if raw == '\'' || (self.auxiliary && raw.is_ascii_uppercase()) {
            return Vec::new();
        }
        let key = raw.to_ascii_lowercase();
        if !key.is_ascii_alphabetic() {
            return Vec::new();
        }
        let auxiliary = self.auxiliary_run(keys, index + 1);
        let next = index + 1 + auxiliary.chars().count();
        let consumed = (next - index) as u8;
        let mut steps = Vec::new();
        if let Some(initial) = self.initial(key) {
            steps.push((
                Syllable {
                    pinyin: initial,
                    auxiliary: auxiliary.clone(),
                    partial: true,
                    initial: true,
                    allowed: Vec::new(),
                },
                next,
                consumed,
            ));
        }
        let allowed: Vec<String> = self
            .zero_initials
            .iter()
            .filter(|((first, _), _)| *first == key)
            .map(|(_, final_)| final_.clone())
            .collect();
        if !allowed.is_empty() {
            let pinyin = common_prefix(&allowed);
            steps.push((
                Syllable {
                    pinyin,
                    auxiliary,
                    partial: true,
                    initial: false,
                    allowed,
                },
                next,
                consumed,
            ));
        }
        steps
    }

    fn walk_all_initials(
        &self,
        keys: &[char],
        index: usize,
        current: &mut Vec<Syllable>,
        lens: &mut Vec<u8>,
        out: &mut Vec<Expansion>,
        seen: &mut HashSet<String>,
    ) {
        if out.len() >= MAX_ABBREVIATION_ALTERNATIVES {
            return;
        }
        let index = Self::skip_apostrophes(keys, index);
        if index >= keys.len() {
            push_current(out, seen, current, lens);
            return;
        }
        for (syllable, next, consumed) in self.abbreviation_steps(keys, index) {
            current.push(syllable);
            lens.push(consumed);
            self.walk_all_initials(keys, next, current, lens, out, seen);
            current.pop();
            lens.pop();
            if out.len() >= MAX_ABBREVIATION_ALTERNATIVES {
                break;
            }
        }
    }

    fn walk_first_complete(
        &self,
        keys: &[char],
        index: usize,
        current: &mut Vec<Syllable>,
        lens: &mut Vec<u8>,
        out: &mut Vec<Expansion>,
        seen: &mut HashSet<String>,
    ) {
        if out.len() >= MAX_ABBREVIATION_ALTERNATIVES {
            return;
        }
        let index = Self::skip_apostrophes(keys, index);
        for (syllable, next, consumed) in self.complete_steps(keys, index) {
            current.push(syllable);
            lens.push(consumed);
            self.walk_all_initials(keys, next, current, lens, out, seen);
            current.pop();
            lens.pop();
            if out.len() >= MAX_ABBREVIATION_ALTERNATIVES {
                break;
            }
        }
    }

    fn append_complete_suffix(
        &self,
        keys: &[char],
        index: usize,
        current: &mut Vec<Syllable>,
        lens: &mut Vec<u8>,
        out: &mut Vec<Expansion>,
        seen: &mut HashSet<String>,
    ) {
        if out.len() >= MAX_ABBREVIATION_ALTERNATIVES {
            return;
        }
        let index = Self::skip_apostrophes(keys, index);
        if index >= keys.len() {
            push_current(out, seen, current, lens);
            return;
        }
        for (syllable, next, consumed) in self.complete_steps(keys, index) {
            current.push(syllable);
            lens.push(consumed);
            self.append_complete_suffix(keys, next, current, lens, out, seen);
            current.pop();
            lens.pop();
            if out.len() >= MAX_ABBREVIATION_ALTERNATIVES {
                break;
            }
        }
    }

    fn walk_leading_initials(
        &self,
        keys: &[char],
        index: usize,
        current: &mut Vec<Syllable>,
        lens: &mut Vec<u8>,
        out: &mut Vec<Expansion>,
        seen: &mut HashSet<String>,
    ) {
        if out.len() >= MAX_ABBREVIATION_ALTERNATIVES {
            return;
        }
        let index = Self::skip_apostrophes(keys, index);
        self.append_complete_suffix(keys, index, current, lens, out, seen);
        if out.len() >= MAX_ABBREVIATION_ALTERNATIVES || index >= keys.len() {
            return;
        }
        for (syllable, next, consumed) in self.abbreviation_steps(keys, index) {
            current.push(syllable);
            lens.push(consumed);
            self.walk_leading_initials(keys, next, current, lens, out, seen);
            current.pop();
            lens.pop();
            if out.len() >= MAX_ABBREVIATION_ALTERNATIVES {
                break;
            }
        }
    }

    /// 解析 fallback：能按两键解完整音节就继续完整解析；某对键拼不成合法音节（或只剩一个键）时，
    /// 把当前键按方案声母 / 零声母组当简拼吃掉，下一键重新作为新音节开头，后续配对不再整体错位。
    fn walk_fallback(
        &self,
        keys: &[char],
        index: usize,
        current: &mut Vec<Syllable>,
        lens: &mut Vec<u8>,
        out: &mut Vec<Expansion>,
        seen: &mut HashSet<String>,
    ) {
        if out.len() >= MAX_ABBREVIATION_ALTERNATIVES {
            return;
        }
        let index = Self::skip_apostrophes(keys, index);
        if index >= keys.len() {
            push_current(out, seen, current, lens);
            return;
        }
        let complete = self.complete_steps(keys, index);
        let steps = if complete.is_empty() {
            self.abbreviation_steps(keys, index)
        } else {
            complete
        };
        for (syllable, next, consumed) in steps {
            current.push(syllable);
            lens.push(consumed);
            self.walk_fallback(keys, next, current, lens, out, seen);
            current.pop();
            lens.pop();
            if out.len() >= MAX_ABBREVIATION_ALTERNATIVES {
                break;
            }
        }
    }

    fn walk_mixed(
        &self,
        keys: &[char],
        index: usize,
        current: &mut Vec<Syllable>,
        lens: &mut Vec<u8>,
        out: &mut Vec<Expansion>,
        seen: &mut HashSet<String>,
    ) {
        if out.len() >= MAX_ABBREVIATION_ALTERNATIVES {
            return;
        }
        let index = Self::skip_apostrophes(keys, index);
        if index >= keys.len() {
            push_current(out, seen, current, lens);
            return;
        }
        for (syllable, next, consumed) in self.complete_steps(keys, index) {
            current.push(syllable);
            lens.push(consumed);
            self.walk_mixed(keys, next, current, lens, out, seen);
            current.pop();
            lens.pop();
            if out.len() >= MAX_ABBREVIATION_ALTERNATIVES {
                return;
            }
        }
        for (syllable, next, consumed) in self.abbreviation_steps(keys, index) {
            current.push(syllable);
            lens.push(consumed);
            self.walk_mixed(keys, next, current, lens, out, seen);
            current.pop();
            lens.pop();
            if out.len() >= MAX_ABBREVIATION_ALTERNATIVES {
                return;
            }
        }
    }

    /// 候选的完整拼音各音节在按键串里实际吃掉多少字节（简拼 1 键 / 全码 2 键 / 辅助码也算）。
    /// 按候选的音节序列对齐按键；对不上返回 `None`（调用方退回旧的按键数估算）。
    pub fn typed_span_for_syllables(&self, keys: &str, syllables: &[String]) -> Option<usize> {
        if syllables.is_empty() {
            return None;
        }
        let chars: Vec<char> = keys.chars().map(|key| self.exchange_key(key)).collect();
        self.align_syllables(&chars, 0, syllables, 0)
            .map(|(end, _)| end)
    }

    /// 候选各音节在按键串里实际对上的辅助码（大写）以及候选是否覆盖了整个按键串。
    /// 逐字辅助码筛选与显示用它：简拼 / 混合读法下按候选自己的音节与按键对齐，不靠整段读法猜。
    pub fn typed_auxiliary_for_syllables(
        &self,
        keys: &str,
        syllables: &[String],
    ) -> Option<(Vec<String>, bool)> {
        if syllables.is_empty() {
            return None;
        }
        let chars: Vec<char> = keys.chars().map(|key| self.exchange_key(key)).collect();
        let (end, auxiliary) = self.align_syllables(&chars, 0, syllables, 0)?;
        let covered_all = chars[end..].iter().all(|key| *key == '\'');
        Some((auxiliary, covered_all))
    }

    fn align_syllables(
        &self,
        keys: &[char],
        index: usize,
        syllables: &[String],
        syllable_index: usize,
    ) -> Option<(usize, Vec<String>)> {
        if syllable_index >= syllables.len() {
            let mut end = index;
            while keys.get(end) == Some(&'\'') {
                end += 1;
            }
            return Some((end, Vec::new()));
        }
        let mut index = index;
        while keys.get(index) == Some(&'\'') {
            index += 1;
        }
        if index >= keys.len() {
            return None;
        }
        let target = cloudime_dictionary::canonical_syllable(&syllables[syllable_index]);
        for (syllable, next, _) in self.complete_steps(keys, index) {
            if cloudime_dictionary::canonical_syllable(&syllable.pinyin) == target
                && let Some((end, mut rest)) =
                    self.align_syllables(keys, next, syllables, syllable_index + 1)
            {
                let mut auxiliary = Vec::with_capacity(rest.len() + 1);
                auxiliary.push(syllable.auxiliary);
                auxiliary.append(&mut rest);
                return Some((end, auxiliary));
            }
        }
        for (syllable, next, _) in self.abbreviation_steps(keys, index) {
            let matched = if !syllable.allowed.is_empty() {
                syllable
                    .allowed
                    .iter()
                    .any(|member| cloudime_dictionary::canonical_syllable(member) == target)
            } else {
                initial_accepts(&syllable.pinyin, target)
            };
            if matched
                && let Some((end, mut rest)) =
                    self.align_syllables(keys, next, syllables, syllable_index + 1)
            {
                let mut auxiliary = Vec::with_capacity(rest.len() + 1);
                auxiliary.push(syllable.auxiliary);
                auxiliary.append(&mut rest);
                return Some((end, auxiliary));
            }
        }
        None
    }

    /// 开了辅助码时**第一个键是大写**（Caps Lock / Shift 卡着）就把它压成小写：大写只能当辅助码，
    /// 开头一个大写本来整段都切不出来。**只动第一个键** —— 后面还可能有辅助码（`YpdoYP` → `ypdoYP`）。
    /// 候选窗里的拼音行与回车原样上屏也跟着用这一份。没开辅助码、或不是大写开头 → 原样返回。
    pub fn lowered_leading_key<'a>(&self, keys: &'a str) -> Cow<'a, str> {
        let mut chars = keys.chars();
        match chars.next().filter(|key| key.is_ascii_uppercase()) {
            Some(first) if self.auxiliary => {
                let rest = chars.as_str();
                let mut out = String::with_capacity(keys.len());
                out.push(first.to_ascii_lowercase());
                out.push_str(rest);
                Cow::Owned(out)
            }
            _ => Cow::Borrowed(keys),
        }
    }

    /// 把一种解法转成**切分**：每个音节都按方案定死，之后**不再交给全键那套切分器**自由切一遍。
    ///
    /// 这一点是硬要求：按键只有方案那一种读法。交给全键的切分器，它还会认**简拼**（`kai` 切成 `k` + `ai`）、
    /// 还会把末尾音节放宽成前缀 —— `ceshi` 解出的 `ce` + `song` + 半个音节会被读成 `ce'shi`，
    /// 于是「测试」混进候选。
    ///
    /// 尾巴上那半个音节（只按了一个键）还不知道是什么音节，按它**可能接出**的音节**一族一份切分**
    /// （调用方按并集查）：声母那一族收成一条前缀（`g` → `g…`），零声母那几族一个音节一份 ——
    /// 首道 `u` 那几族是 `e` / `ei` / `eng`，它们互不为前缀，收成公共前缀 `e…` 会把同前缀的 `en` / `er`
    /// 也放进来。一个都接不出来时尾巴不参与，只按已经完整的音节读；连一个完整音节都没有就是空表。
    /// （半音节后面紧跟辅助码、而且那个键有**声母**的（`yH`）在 `walk` 里已经按 `partial` 音节记进
    /// `syllables` 了，不走这里；这里管的是没声母的那些键（`aH` 这种）与不带码的半个音节。）
    pub fn segmentations(&self, expansion: &Expansion) -> Vec<Segmentation> {
        let head: Vec<crate::parser::Syllable> = expansion
            .syllables
            .iter()
            .map(|syllable| {
                let mut result = if !syllable.partial {
                    crate::parser::Syllable::complete(&syllable.pinyin)
                } else if !syllable.allowed.is_empty() {
                    crate::parser::Syllable::group(&syllable.pinyin, syllable.allowed.clone())
                } else if syllable.initial {
                    crate::parser::Syllable::initial(&syllable.pinyin)
                } else {
                    crate::parser::Syllable::partial(&syllable.pinyin)
                };
                result.auxiliary = syllable.auxiliary.clone();
                result
            })
            .collect();
        let mut out: Vec<Segmentation> = Vec::new();
        if let Some(first) = expansion
            .trailing
            .chars()
            .next()
            .map(|first| first.to_ascii_lowercase())
        {
            if let Some(initial) = self.initial(first)
                && self
                    .pair_syllables(first)
                    .any(|syllable| initial_accepts(&initial, &syllable))
            {
                let mut syllables = head.clone();
                let mut tail = crate::parser::Syllable::initial(&initial);
                tail.auxiliary = expansion.trailing_auxiliary.clone();
                syllables.push(tail);
                out.push(Segmentation { syllables });
            }
            for ((key, _), final_) in &self.zero_initials {
                if *key == first {
                    let mut syllables = head.clone();
                    let mut tail = crate::parser::Syllable::complete(final_);
                    tail.auxiliary = expansion.trailing_auxiliary.clone();
                    syllables.push(tail);
                    out.push(Segmentation { syllables });
                }
            }
        }
        if out.is_empty() && !head.is_empty() {
            out.push(Segmentation { syllables: head });
        }
        out
    }

    /// 这个键当头键、第二个键还不知道时，后面可能接出的音节（第二个键取遍所有键）。
    fn pair_syllables(&self, first: char) -> impl Iterator<Item = String> {
        self.remapping
            .keys()
            .flat_map(move |second| self.syllable(first, *second))
    }

    /// 前 `count` 个音节在按键串里占几个键（`'` 也算，辅助码算它那个音节的）。
    ///
    /// 第 `count` 个音节只有半个（尾巴上那一个键）时按 1 个键补上 —— 双拼查候选时的「覆盖多少」用
    /// **按键数**，不用读法里的字母数：同一段按键的几种切法得用同一把尺子量，不然尾巴那半个音节的
    /// 几种猜法会互相压（`a` 的 `ang` 比 `a` 长，候选就全被 `ang` 那一族占了）。
    pub fn typed_covered(&self, keys: &str, count: usize) -> usize {
        self.typed_span(keys, count)
            .or_else(|| {
                self.typed_span(keys, count.saturating_sub(1))
                    .map(|keys| keys + 1)
            })
            .unwrap_or(0)
    }

    /// 物理键互换：在查键位表**之前**做（`(y, z)` = 打 z 出 y、打 y 出 z），大小写跟着走。
    fn exchange_key(&self, key: char) -> char {
        for (left, right) in &self.exchange {
            if key.eq_ignore_ascii_case(left) {
                return if key.is_ascii_uppercase() {
                    right.to_ascii_uppercase()
                } else {
                    *right
                };
            }
            if key.eq_ignore_ascii_case(right) {
                return if key.is_ascii_uppercase() {
                    left.to_ascii_uppercase()
                } else {
                    *left
                };
            }
        }
        key
    }

    /// 前 `count` 个音节在**按键串**里占多少字节（一个音节两键 + 紧跟的辅助码，中间的 `'` 也算上）。
    ///
    /// 双拼敲的不是拼音本身（`vhgo` → `zhong'guo`），选中候选时靠它把「候选吃了几个音节」换算回
    /// 缓冲区要吃掉多少键 —— 不然选完候选拼音串里还留着原来的按键。键不够返回 `None`。
    pub fn typed_span(&self, keys: &str, count: usize) -> Option<usize> {
        let chars: Vec<char> = keys.chars().collect();
        let (mut index, mut syllables, mut bytes) = (0, 0, 0);
        while syllables < count {
            // `'` 只是强制分词，跟着吃掉、不算一个音节
            if chars.get(index) == Some(&'\'') {
                bytes += 1;
                index += 1;
                continue;
            }
            // 一个音节两键
            let first = chars.get(index)?;
            let second = chars.get(index + 1)?;
            bytes += first.len_utf8() + second.len_utf8();
            index += 2;
            // 开了辅助码：紧跟音节的大写字母（最多 [`MAX_AUXILIARY`] 位）也算这个音节的键
            let mut auxiliary = 0;
            while self.auxiliary
                && auxiliary < MAX_AUXILIARY
                && chars.get(index).is_some_and(char::is_ascii_uppercase)
            {
                bytes += chars[index].len_utf8();
                index += 1;
                auxiliary += 1;
            }
            syllables += 1;
        }
        Some(bytes)
    }

    /// 原始按键的分词显示：按键按音节用半角 `'` 隔开（`vhgo` → `vh'go`，辅助码贴着它那个音节）。
    ///
    /// `show_raw_input` 开着时拼音行走它 —— 光给一串按键看不出打了几段。
    pub fn typed_marked(&self, keys: &str) -> String {
        let chars: Vec<char> = keys.chars().collect();
        let mut groups: Vec<String> = Vec::new();
        let mut index = 0;
        while index < chars.len() {
            // 用户自己敲的 `'` 只是分词，跳过（分隔符由下面统一补）
            if chars[index] == '\'' {
                index += 1;
                continue;
            }
            // 一个音节两键（末尾那半个音节就按剩下的算）；用户自己敲的 `'` 当场结束这一段 ——
            // 手动分词后**一个键也算一段**（简拼，`y'd` → `y'` + `d`）
            let end = (index + 2).min(chars.len());
            let mut group: String = chars[index..end]
                .iter()
                .take_while(|key| **key != '\'')
                .collect();
            index += group.len().max(1);
            if index < chars.len() && chars.get(index) == Some(&'\'') {
                index += 1;
            }
            // 开了辅助码：紧跟音节的大写字母贴着这个音节
            let mut auxiliary = 0;
            while self.auxiliary
                && auxiliary < MAX_AUXILIARY
                && chars.get(index).is_some_and(char::is_ascii_uppercase)
            {
                group.push(chars[index]);
                index += 1;
                auxiliary += 1;
            }
            groups.push(group);
        }
        groups.join("'")
    }

    /// 按给定切分的音节分组显示原始按键：完整音节两键、简拼一键、辅助码贴前一个音节；
    /// 按键与切分对不上（多出按键等）返回 `None`，调用方退回 [`Self::typed_marked`]。
    pub fn typed_marked_segmentation(
        &self,
        keys: &str,
        syllables: &[crate::parser::Syllable],
    ) -> Option<String> {
        let chars: Vec<char> = keys.chars().collect();
        let mut groups = Vec::with_capacity(syllables.len());
        let mut index = 0;
        for syllable in syllables {
            while chars.get(index) == Some(&'\'') {
                index += 1;
            }
            let available = chars.get(index..).unwrap_or_default();
            if available.is_empty() {
                return None;
            }
            let take = if syllable.complete
                && available.len() >= 2
                && available[1] != '\''
                && !(self.auxiliary && available[1].is_ascii_uppercase())
            {
                2
            } else {
                1
            };
            let region = &available[..take.min(available.len())];
            if region.contains(&'\'') {
                return None;
            }
            let mut group: String = region.iter().collect();
            index += region.len();
            if self.auxiliary {
                let mut auxiliary = 0;
                while auxiliary < MAX_AUXILIARY
                    && chars.get(index).is_some_and(char::is_ascii_uppercase)
                {
                    group.push(chars[index]);
                    index += 1;
                    auxiliary += 1;
                }
            }
            groups.push(group);
        }
        if chars[index..].iter().any(|key| *key != '\'') {
            return None;
        }
        Some(groups.join("'"))
    }

    fn walk(&self, keys: &[char], index: usize, done: Vec<Syllable>, out: &mut Vec<Expansion>) {
        if out.len() >= MAX_ALTERNATIVES {
            return;
        }
        if index >= keys.len() {
            out.push(Expansion {
                syllables: done,
                key_lens: Vec::new(),
                trailing: String::new(),
                trailing_auxiliary: String::new(),
            });
            return;
        }
        // `'` 只是强制分词，本身不上屏
        if keys[index] == '\'' {
            self.walk(keys, index + 1, done, out);
            return;
        }
        // 用户**手动用 `'` 分了词**：这一段**一个键**就够 —— 这个键按它的**声母**当简拼
        // （`y'd` 匹配「云朵」：`y` 是「云」的声母、`d` 是「朵」的声母；`d` 在末尾，走下面的半音节那支）。
        // 简拼后面也能跟辅助码（`yH'd`），那段大写照样算这一个音节的。
        if let Some(initial) = self.initial(keys[index]) {
            let auxiliary = self.auxiliary_run(keys, index + 1);
            let end = index + 1 + auxiliary.chars().count();
            if keys.get(end) == Some(&'\'') {
                let mut next = done.clone();
                next.push(Syllable {
                    pinyin: initial,
                    auxiliary,
                    partial: true,
                    initial: true,
                    allowed: Vec::new(),
                });
                self.walk(keys, end + 1, next, out);
                return;
            }
        }
        // 一个音节两键；只剩一个键就是「还在打的那半个音节」，原样带着（不是字母就不管，调用方放行）
        if index + 1 >= keys.len() {
            // 开了辅助码：大写是辅助码，落单的大写没有音节可挂 → 这一支什么都不出
            let lone = keys[index];
            let is_auxiliary = self.auxiliary && lone.is_ascii_uppercase();
            if lone.is_ascii_alphabetic() && !is_auxiliary {
                out.push(Expansion {
                    syllables: done,
                    key_lens: Vec::new(),
                    trailing: lone.to_string(),
                    trailing_auxiliary: String::new(),
                });
            }
            return;
        }
        let (first, second) = (keys[index], keys[index + 1]);
        // 开了辅助码：**半音节后面直接跟辅助码**（`yH` = 「要」只按了第一键 `y` 就敲 `H`，第二键跳过）——
        // 第二键位置上是**大写**就是这种写法。这个键有**声母**时按「声母 + 码」当**简拼**记下来，
        // 后面还能接着打（`yHd`：`y` 带码 `H`，`d` 起下一段）。
        // 没有声母的键（`a` / `o` / `u` 这些零声母韵母的键）第一键定不下读法，只能当**末尾**那半个
        // 音节 —— 读法由 [`Self::segmentations`] 从 `trailing` 凑，几种可能的韵母都留着。
        // 码已经跑到上限、后面还是大写（`yHDSAB`）说明是打错的码，这一支什么都不出。
        if self.auxiliary && second.is_ascii_uppercase() {
            if !first.is_ascii_uppercase() {
                let auxiliary = self.auxiliary_run(keys, index + 1);
                let end = index + 1 + auxiliary.chars().count();
                let truncated = auxiliary.chars().count() >= MAX_AUXILIARY
                    && keys.get(end).is_some_and(char::is_ascii_uppercase);
                if !truncated {
                    match self.initial(first) {
                        Some(initial) => {
                            let mut next = done.clone();
                            next.push(Syllable {
                                pinyin: initial,
                                auxiliary,
                                partial: true,
                                initial: true,
                                allowed: Vec::new(),
                            });
                            self.walk(keys, end, next, out);
                        }
                        None if end >= keys.len() && first.is_ascii_alphabetic() => {
                            out.push(Expansion {
                                syllables: done,
                                key_lens: Vec::new(),
                                trailing: first.to_string(),
                                trailing_auxiliary: auxiliary,
                            });
                        }
                        None => {}
                    }
                }
            }
            return;
        }
        // 开了辅助码：**小写才是拼音键**（大写是辅助码，只能跟在完整音节或半音节后面 —— 上面两步已经收过）
        // —— 音节位上出现大写就说明打错了，这一支解不出东西（`RFvf` 这种混用不合法）
        if self.auxiliary && first.is_ascii_uppercase() {
            return;
        }
        // 开了辅助码：紧跟音节的大写字母（最多 4 位）属于这个音节，不算分词
        let auxiliary = self.auxiliary_run(keys, index + 2);
        let consumed = 2 + auxiliary.len();
        for pinyin in self.syllable(first, second) {
            let mut next = done.clone();
            next.push(Syllable {
                pinyin,
                auxiliary: auxiliary.clone(),
                partial: false,
                initial: false,
                allowed: Vec::new(),
            });
            self.walk(keys, index + consumed, next, out);
        }
    }

    /// 从 `from` 开始那串辅助码（大写字母，最多 [`MAX_AUXILIARY`] 位）；没开辅助码就是空的。
    fn auxiliary_run(&self, keys: &[char], from: usize) -> String {
        let mut run = String::new();
        if self.auxiliary {
            let mut look = from;
            while look < keys.len()
                && run.chars().count() < MAX_AUXILIARY
                && keys[look].is_ascii_uppercase()
            {
                run.push(keys[look]);
                look += 1;
            }
        }
        run
    }

    /// 两键能拼出哪些音节（可能多个：同键多义，以及「声母 + 韵母」与「零声母」两条路）。
    fn syllable(&self, first: char, second: char) -> Vec<String> {
        let first = first.to_ascii_lowercase();
        let second = second.to_ascii_lowercase();
        let mut out = Vec::new();
        if let Some(initial) = self.initial(first)
            && let Some(finals) = self.finals(second)
        {
            for final_ in finals {
                out.push(spelled(&initial, final_));
            }
        }
        if let Some(zero) = self.zero_initials.get(&(first, second)) {
            out.push(zero.clone());
        }
        // 只留**合法音节**：`sh` + `iang`（`l` 键两义）这种组合不是拼音，丢掉才不会挡住同键另一义的 `shuang`。
        // 上游 `Scheme::syllable` 就是拿 `parser::is_syllable` 这么筛的。
        out.retain(|pinyin| crate::parser::is_syllable(pinyin));
        out
    }

    /// 这个键当声母时是什么：键位表写了声母就用它，否则是单字母声母时用字母本身。
    fn initial(&self, key: char) -> Option<String> {
        if let Some(initial) = self
            .remapping
            .get(&key)
            .and_then(|mapping| mapping.initials.first())
        {
            return Some(initial.clone());
        }
        SINGLE_INITIALS.contains(key).then(|| key.to_string())
    }

    /// 这个键的韵母（没写韵母就是没有）。
    fn finals(&self, key: char) -> Option<&[String]> {
        let mapping = self.remapping.get(&key)?;
        (!mapping.finals.is_empty()).then_some(mapping.finals.as_slice())
    }
}

fn common_prefix(values: &[String]) -> String {
    let mut prefix = values.first().cloned().unwrap_or_default();
    for value in values.iter().skip(1) {
        while !value.starts_with(&prefix) {
            prefix.pop();
        }
    }
    prefix
}

fn initial_accepts(initial: &str, syllable: &str) -> bool {
    let actual =
        if syllable.starts_with("zh") || syllable.starts_with("ch") || syllable.starts_with("sh") {
            &syllable[..2]
        } else {
            &syllable[..syllable.len().min(1)]
        };
    actual == initial
}

fn push_current(
    out: &mut Vec<Expansion>,
    seen: &mut HashSet<String>,
    syllables: &[Syllable],
    lens: &[u8],
) {
    push_unique_expansion(
        out,
        seen,
        Expansion {
            syllables: syllables.to_vec(),
            key_lens: lens.to_vec(),
            trailing: String::new(),
            trailing_auxiliary: String::new(),
        },
    );
}

fn push_unique_expansion(
    out: &mut Vec<Expansion>,
    seen: &mut HashSet<String>,
    expansion: Expansion,
) {
    if out.len() >= MAX_ABBREVIATION_ALTERNATIVES {
        return;
    }
    let mut signature = String::new();
    for syllable in &expansion.syllables {
        signature.push_str(&syllable.pinyin);
        signature.push('|');
        if syllable.partial {
            signature.push('~');
        }
        if syllable.initial {
            signature.push('i');
        }
        if !syllable.allowed.is_empty() {
            signature.push('g');
            for member in &syllable.allowed {
                signature.push_str(member);
                signature.push(',');
            }
        }
        signature.push_str(&syllable.auxiliary);
        signature.push(';');
    }
    signature.push_str(&expansion.trailing);
    signature.push('/');
    signature.push_str(&expansion.trailing_auxiliary);
    if seen.insert(signature) {
        out.push(expansion);
    }
}

/// 声母 + 韵母 → 音节。`j` / `q` / `x` / `y` 后的 `ü` 现在统一写 `v`（`j` + `ve` = `jve`），与词库一致；
/// 标准写法 `jue` 由 `canonical_syllable` 归一，不会再被「只留合法音节」筛掉。`l` / `n` 后的 `v` 本来就是写法。
fn spelled(initial: &str, final_: &str) -> String {
    format!("{initial}{final_}")
}

/// 辅助码表：Core 不读文件，表由 platform 读出来后注入（与重打分那套「注入 trait」一个路子）。
/// `Send` 让带辅助码表的 `Engine` 也能放进 MCP 的 blocking 查询线程。
pub trait AuxiliaryTable: Send {
    /// 这个词的码（都按大写）；没有这个词就是 `None`。
    fn codes(&self, word: &str) -> Option<&[String]>;

    /// 这个字有没有**以敲的这几位开头**的码（大小写不敏感；一个词多个码时任一个以它开头就算有）。
    ///
    /// 是**前缀**不是全等：`侧` 的码是 `RS`，只敲了 `R` 也算命中（那一位还没敲完，候选照旧在里面，
    /// 候选右侧那段码会把已经敲上的 `R` 画下划线）。
    fn matches(&self, word: &str, typed: &str) -> bool {
        self.codes(word)
            .is_some_and(|codes| codes.iter().any(|code| is_prefix(typed, code)))
    }
}

/// 敲的这几位是不是表里那条码的**前缀**（大小写不敏感）。空串不算（那是「没敲码」）。
pub(crate) fn is_prefix(typed: &str, code: &str) -> bool {
    !typed.is_empty()
        && code
            .get(..typed.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(typed))
}

/// 这个候选能不能过辅助码这关：**逐字对应**，敲的码是表里那条码的**前缀**就算命中。
///
/// `words` 是候选的词：词文本 + **这个词每个字敲的辅助码**（空串 = 那个字没敲码；长度 = 词的字数）。
/// 判定顺序：**先找词**（把敲的码按字连起来，是词表里那条整码的前缀就算命中）；**对不上再逐字查表**
/// （敲了码的那个字，它的码得以敲的码开头；没敲码的字不参与）。一个字都没敲码的词不参与筛选；
/// 敲了码、对不上 → 这个候选丢掉（辅助码**只筛选**，不排序）。
pub fn keeps(words: &[(String, Vec<String>)], table: &dyn AuxiliaryTable) -> bool {
    words
        .iter()
        .all(|(text, typed)| keeps_word(text, typed, table))
}

fn keeps_word(text: &str, typed: &[String], table: &dyn AuxiliaryTable) -> bool {
    let chars: Vec<char> = text.chars().collect();
    let count = chars.len();
    if count == 0 {
        return false;
    }
    // 这个词一个字都没敲码：不参与筛选（辅助码只筛「敲了码、但对不上」的那些）
    if typed.iter().all(|code| code.is_empty()) {
        return true;
    }
    // 先找词：词表里的整条码
    let joined: String = typed.concat();
    if let Some(codes) = table.codes(text) {
        for code in codes {
            // 整条码：把敲的码按字连起来，是它的**前缀**就算命中（`PD` 对「爱情」的 `PDXH`，敲一半也算）
            if is_prefix(&joined, code) {
                return true;
            }
            // 或者一格一位切开比（传统单字母码：`K` + `F` 对「开发」的 `KF`）
            let letters: Vec<char> = code.chars().collect();
            if letters.len() == count
                && (0..count).all(|index| {
                    typed.get(index).is_none_or(|typed| {
                        typed.is_empty() || is_prefix(typed, &letters[index].to_string())
                    })
                })
            {
                return true;
            }
        }
    }
    // 再逐字查表：敲了码的那个字，它的码得以敲的码开头；没敲码的字不参与
    (0..count).all(|index| {
        typed
            .get(index)
            .is_none_or(|code| code.is_empty() || table.matches(&chars[index].to_string(), code))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 自然码（与内置样例同一张表）。
    fn natural() -> Table {
        let mut remapping: BTreeMap<char, KeyMapping> = BTreeMap::new();
        let mut put = |key: &str, initials: &str, finals: &str| {
            let character = key.chars().next().unwrap();
            remapping.insert(
                character,
                KeyMapping {
                    initials: initials
                        .split(',')
                        .filter(|text| !text.is_empty())
                        .map(str::to_owned)
                        .collect(),
                    finals: finals
                        .split(',')
                        .filter(|text| !text.is_empty())
                        .map(str::to_owned)
                        .collect(),
                },
            );
        };
        put("v", "zh", "ui,v");
        put("i", "ch", "i");
        put("u", "sh", "u");
        put("a", "", "a");
        put("b", "", "ou");
        put("c", "", "iao");
        put("d", "", "iang,uang");
        put("e", "", "e");
        put("f", "", "en");
        put("g", "", "eng");
        put("h", "", "ang");
        put("j", "", "an");
        put("k", "", "ao");
        put("l", "", "ai");
        put("m", "", "ian");
        put("n", "", "in");
        put("o", "", "uo,o");
        put("p", "", "un");
        put("q", "", "iu");
        put("r", "", "uan");
        put("s", "", "iong,ong");
        put("t", "", "ve,ue");
        put("w", "", "ia,ua");
        put("x", "", "ie");
        put("y", "", "uai,ing");
        put("z", "", "ei");
        // 自然码的零声母（与内置样例的 [Shengmu] 一致）
        let zero_initials = [
            ("aa", "a"),
            ("oo", "o"),
            ("ee", "e"),
            ("ai", "ai"),
            ("ei", "ei"),
            ("ao", "ao"),
            ("ou", "ou"),
            ("an", "an"),
            ("en", "en"),
            ("ah", "ang"),
            ("eg", "eng"),
            ("er", "er"),
        ]
        .into_iter()
        .map(|(keys, final_)| {
            let mut chars = keys.chars();
            (
                (chars.next().unwrap(), chars.next().unwrap()),
                final_.to_owned(),
            )
        })
        .collect();
        Table {
            zero_initials,
            remapping,
            exchange: Vec::new(),
            auxiliary: false,
        }
    }

    /// 两键一个音节，拼成完整拼音（`ypdo` → `yun'duo`）。
    #[test]
    fn two_keys_per_syllable() {
        let expansions = natural().expand("ypdo");
        let pinyin: Vec<String> = expansions.iter().map(Expansion::to_pinyin).collect();
        assert!(pinyin.contains(&"yun'duo".to_owned()), "{pinyin:?}");
        // `o` 键两义（uo / o），但 `do` 不是合法音节 → 不会被翻出来
        assert!(!pinyin.contains(&"yun'do".to_owned()), "{pinyin:?}");
        assert!(
            expansions
                .iter()
                .all(|expansion| expansion.syllables.len() == 2)
        );
        // 声母是翘舌时按表里的来：`vi` → zhi
        let pinyin: Vec<String> = natural()
            .expand("vi")
            .iter()
            .map(Expansion::to_pinyin)
            .collect();
        assert!(pinyin.contains(&"zhi".to_owned()), "{pinyin:?}");
    }

    /// 解法直接变成切分：音节按方案定死（之后不再交给全键那套切）；尾巴上那半个音节按它
    /// **可能接出**的音节一族一份切分。
    #[test]
    fn segmentations_follow_the_scheme() {
        let join = |table: &Table, keys: &str| -> Vec<String> {
            table
                .expand(keys)
                .into_iter()
                .next()
                .map(|expansion| {
                    table
                        .segmentations(&expansion)
                        .iter()
                        .map(|segmentation| segmentation.joined("'"))
                        .collect()
                })
                .unwrap_or_default()
        };

        let table = natural();
        // `ypdo` → `yun'duo`，没有尾巴
        let readings = join(&table, "ypdo");
        assert_eq!(readings, vec!["yun'duo".to_owned()], "{readings:?}");

        // 尾巴上那半个音节（`ypd` 的 `d`）：声母那一族收成一条前缀（`d` 开头那些音节）
        let readings = join(&table, "ypd");
        assert_eq!(readings, vec!["yun'd".to_owned()], "{readings:?}");
        let expansion = table.expand("ypd").into_iter().next().unwrap();
        let readings = table.segmentations(&expansion);
        assert!(!readings[0].syllables[1].complete, "半个音节按前缀算");

        // 只有零声母那几组的键（`o` → `o` / `ou`）：一个音节一份，不收成公共前缀 `o…`
        let readings = join(&table, "o");
        assert_eq!(
            readings,
            vec!["o".to_owned(), "ou".to_owned()],
            "{readings:?}"
        );

        // 两族都收：`e` 既接 `sh…`（一条前缀），又接零声母的 `e` / `ei` / `eng`（各一份）
        let mut table = natural();
        table.remapping.insert(
            'e',
            KeyMapping {
                initials: vec!["sh".to_owned()],
                finals: vec!["e".to_owned()],
            },
        );
        let readings = join(&table, "e");
        assert_eq!(
            readings,
            vec![
                "sh".to_owned(),
                "e".to_owned(),
                "eng".to_owned(),
                "ei".to_owned(),
                "en".to_owned(),
                "er".to_owned()
            ],
            "{readings:?}"
        );

        // 这个键接不出任何音节（清掉零声母表后的 `a`）：尾巴不参与，只按完整的音节读
        let mut table = natural();
        table.zero_initials.clear();
        assert_eq!(join(&table, "ypa"), vec!["yun".to_owned()]);
        // 连一个完整音节都没有：这个解法没有读法
        assert!(join(&table, "a").is_empty(), "{:?}", join(&table, "a"));
    }

    /// `j` / `q` / `x` / `y` 后面的 `ü` 统一写 `v`：方案里的 `ve` 键（首道 `b = "ve"`）
    /// 按下去出「觉」（`jve`），标准 `jue` 也由 `canonical_syllable` 归一。
    #[test]
    fn u_umlaut_is_written_as_v_after_jqxy() {
        let mut table = natural();
        table.remapping.insert(
            'b',
            KeyMapping {
                initials: Vec::new(),
                finals: vec!["ve".to_owned()],
            },
        );
        let pinyin = |keys: &str| -> Vec<String> {
            table
                .expand(keys)
                .iter()
                .map(Expansion::to_pinyin)
                .collect()
        };
        // `lb` = l + ve → lve（本身就是标准写法，不动）
        assert!(
            pinyin("lb").contains(&"lve".to_owned()),
            "{:?}",
            pinyin("lb")
        );
        // `jb` = j + ve → jve（ü 统一写 v）
        assert!(
            pinyin("jb").contains(&"jve".to_owned()),
            "{:?}",
            pinyin("jb")
        );
        assert!(
            pinyin("qb").contains(&"qve".to_owned()),
            "{:?}",
            pinyin("qb")
        );
        assert!(
            pinyin("xb").contains(&"xve".to_owned()),
            "{:?}",
            pinyin("xb")
        );
        assert!(
            pinyin("yb").contains(&"yve".to_owned()),
            "{:?}",
            pinyin("yb")
        );
    }

    /// 同键多义里**不合法的组合直接丢掉**（`sh` + `iang` 不是拼音），免得挡住同键另一条义（`shuang`）。
    #[test]
    fn illegal_combinations_are_dropped() {
        let mut table = natural();
        table.remapping.insert(
            'l',
            KeyMapping {
                initials: Vec::new(),
                finals: vec!["iang".to_owned(), "uang".to_owned()],
            },
        );
        let pinyin: Vec<String> = table
            .expand("ul")
            .iter()
            .map(Expansion::to_pinyin)
            .collect();
        assert!(pinyin.contains(&"shuang".to_owned()), "{pinyin:?}");
        assert!(!pinyin.contains(&"shiang".to_owned()), "{pinyin:?}");
    }

    /// 同键多义两端都试：`lt` → lve / lue。
    #[test]
    fn ambiguous_finals_give_both() {
        let pinyin: Vec<String> = natural()
            .expand("lt")
            .iter()
            .map(Expansion::to_pinyin)
            .collect();
        assert!(pinyin.contains(&"lve".to_owned()), "{pinyin:?}");
        assert!(pinyin.contains(&"lue".to_owned()), "{pinyin:?}");
    }

    /// 零声母完全按 `[Shengmu]` 的表来：写了哪两键就是哪个音节，没写的解不出来。
    #[test]
    fn zero_initials_come_from_the_table() {
        let pinyin = |keys: &str| -> Vec<String> {
            natural()
                .expand(keys)
                .iter()
                .map(Expansion::to_pinyin)
                .collect()
        };
        // 特例：`aa` 是 a、`oo` 是 o、`ee` 是 e
        assert!(pinyin("aa").contains(&"a".to_owned()), "{:?}", pinyin("aa"));
        assert!(pinyin("oo").contains(&"o".to_owned()), "{:?}", pinyin("oo"));
        // 双韵母照原样：爱 = `ai`；昂 = `ah`（ang 的键是 h）
        assert!(
            pinyin("ai").contains(&"ai".to_owned()),
            "{:?}",
            pinyin("ai")
        );
        assert!(
            pinyin("ah").contains(&"ang".to_owned()),
            "{:?}",
            pinyin("ah")
        );
        assert!(
            pinyin("er").contains(&"er".to_owned()),
            "{:?}",
            pinyin("er")
        );
        // 表里没写就解不出来
        let mut table = natural();
        table.zero_initials.clear();
        assert!(table.expand("aa").is_empty(), "没写零声母就解不出来");
    }

    /// 开了辅助码：**小写才是拼音键，大写是辅助码**。
    ///
    /// 大写只能跟在**完整音节**后面（当那个音节的辅助码），或者跟在**半音节**后面（第二键跳过、
    /// 直接敲辅助码，`vI` 这种；敲完还能接着打下一段）；第一个键大写、**落单的大写**、
    /// 码超过 4 位都解不出来（`RFvf` 这种大小写混用不合法）。**没开辅助码时大写仍当拼音**
    /// （Shift 打字照旧，大小写不敏感）。
    #[test]
    fn uppercase_is_only_an_auxiliary_code() {
        let mut table = natural();
        table.auxiliary = true;
        assert!(table.expand("Vi").is_empty(), "第一个键大写 → 解不出来");
        assert!(
            table.expand("RFvf").is_empty(),
            "第一个键大写、后面又混大写 → 解不出来"
        );
        assert!(table.expand("V").is_empty(), "落单的大写没有音节可挂");
        // 半音节 + 辅助码：`vI` = 只按了 `v`（zh）就敲 `I`
        let expansions = table.expand("vI");
        assert_eq!(expansions.len(), 1, "{expansions:?}");
        assert!(expansions[0].syllables[0].partial);
        assert_eq!(expansions[0].syllables[0].pinyin, "zh");
        assert_eq!(expansions[0].syllables[0].auxiliary, "I");
        assert!(
            expansions[0].trailing.is_empty(),
            "第二键还没打，但这一段已经收完"
        );
        // 半音节带码之后还能接着打：`vIf` = `v`（zh）带码 `I` + 下一段的第一个键
        let expansions = table.expand("vIf");
        assert_eq!(expansions.len(), 1, "{expansions:?}");
        assert_eq!(expansions[0].syllables[0].auxiliary, "I");
        assert_eq!(expansions[0].trailing, "f");

        // 跟在完整音节后面才是辅助码
        let expansions = table.expand("uuC");
        assert_eq!(expansions.len(), 1, "{expansions:?}");
        assert_eq!(expansions[0].syllables[0].pinyin, "shu");
        assert_eq!(expansions[0].syllables[0].auxiliary, "C");

        // 没开辅助码时大写仍当拼音
        let pinyin: Vec<String> = natural()
            .expand("Vi")
            .iter()
            .map(Expansion::to_pinyin)
            .collect();
        assert!(pinyin.contains(&"zhi".to_owned()), "{pinyin:?}");
    }

    /// `'` 强制分词，而且不上屏（`'` 只用于分词）。
    #[test]
    fn apostrophe_forces_a_boundary_and_is_not_typed() {
        let expansions = natural().expand("yp'do");
        let pinyin: Vec<String> = expansions.iter().map(Expansion::to_pinyin).collect();
        assert!(pinyin.contains(&"yun'duo".to_owned()), "{pinyin:?}");
        assert!(
            expansions
                .iter()
                .all(|expansion| !expansion.to_pinyin().contains("''")),
            "连着两个 `'` 不该出现"
        );
    }

    /// 开了辅助码：音节后跟的大写字母是辅助码（不分词），小写字母就是下一个音节。
    #[test]
    fn uppercase_after_a_syllable_is_an_auxiliary_code() {
        let mut table = natural();
        table.auxiliary = true;
        // uuC：不分词，C 是 `shu`（sh + u）的辅助码
        let expansions = table.expand("uuC");
        assert_eq!(expansions.len(), 1, "{expansions:?}");
        assert_eq!(expansions[0].syllables.len(), 1);
        assert_eq!(expansions[0].syllables[0].pinyin, "shu");
        assert_eq!(expansions[0].syllables[0].auxiliary, "C");
        // uu'c：强制分词 → `uu` 一个音节，`c` 是还在打的半个音节
        let expansions = table.expand("uu'c");
        assert_eq!(expansions[0].syllables.len(), 1, "{expansions:?}");
        assert_eq!(expansions[0].trailing, "c");
        assert!(
            expansions[0]
                .syllables
                .iter()
                .all(|syllable| syllable.auxiliary.is_empty())
        );
        // 没开辅助码时大写不算辅助码（按同一个键解）
        let expansions = natural().expand("uuC");
        assert!(
            expansions[0]
                .syllables
                .iter()
                .all(|syllable| syllable.auxiliary.is_empty())
        );
        // 辅助码最多 4 位：`uuABCDuu` 里只有前 4 个大写算辅助码，后面 `uu` 是下一个音节
        let expansions = table.expand("uuABCDuu");
        assert_eq!(expansions[0].syllables.len(), 2, "{expansions:?}");
        assert_eq!(expansions[0].syllables[0].auxiliary, "ABCD");
        assert_eq!(expansions[0].syllables[1].auxiliary, "");
    }

    /// 尾巴上那**半个音节**（只按了第一键）后面也能直接跟辅助码（`yH` = 「要」只按了 `y` 就敲 `H`），
    /// 最多 4 位；**敲完还能接着打下一段**（`yHd`：`y` 带码 `H`、`d` 起下一段）；键上没有声母
    /// （`a` / `o` 这类零声母韵母的键）时第一键定不下读法，只能当末尾那半个音节（读法由
    /// `segmentations` 从 `trailing` 凑）；只有大写、没有半音节时什么都不出。
    #[test]
    fn a_half_syllable_can_carry_an_auxiliary_code() {
        let mut table = natural();
        table.auxiliary = true;
        let expansions = table.expand("yH");
        assert_eq!(expansions.len(), 1, "{expansions:?}");
        let syllable = &expansions[0].syllables[0];
        assert_eq!(syllable.pinyin, "y");
        assert!(syllable.partial, "按简拼记：第二键还没打，按前缀查");
        assert_eq!(syllable.auxiliary, "H");
        assert!(expansions[0].trailing.is_empty(), "这一段已经收完");

        // 敲完还能接着打：`yHd` = `y` 带码 `H` + 尾巴上那半个音节 `d`
        let expansions = table.expand("yHd");
        assert_eq!(expansions.len(), 1, "{expansions:?}");
        assert_eq!(expansions[0].syllables.len(), 1);
        assert_eq!(expansions[0].syllables[0].auxiliary, "H");
        assert!(expansions[0].syllables[0].partial);
        assert_eq!(expansions[0].trailing, "d");

        // 没声母的键（`a`）：凑不出简拼，只能当末尾那半个音节，码记在尾巴上
        let expansions = table.expand("aH");
        assert_eq!(expansions.len(), 1, "{expansions:?}");
        assert!(expansions[0].syllables.is_empty(), "第一键定不下读法");
        assert_eq!(expansions[0].trailing, "a");
        assert_eq!(expansions[0].trailing_auxiliary, "H");

        // 最多 4 位；码跑到上限、后面还是大写 → 打错的码，整段解不出来
        assert_eq!(table.expand("yHDSA")[0].syllables[0].auxiliary, "HDSA");
        assert!(table.expand("yHDSAB").is_empty());
        // 落单的大写没有音节可挂 → 什么都不出
        assert!(table.expand("H").is_empty());
        // 没开辅助码时大写仍按拼音键解（两个键一个音节，没有尾巴）
        let plain = natural().expand("yH");
        assert!(!plain.is_empty(), "没开辅助码时大写按拼音键解");
        assert!(plain.iter().all(|expansion| expansion.trailing.is_empty()));
    }

    /// **手动分词时能用简拼**：`'` 分段以后一段**一个键**就够，这个键按它的声母算 ——
    /// `y'd` 匹配「云朵」（`y` 是「云」的声母、`d` 是「朵」的声母；末尾那段照旧按半音节算）。
    /// 简拼后面也能跟辅助码（`yH'd`）；不分词时仍然是「两键一个音节」，不按简拼读。
    #[test]
    fn a_manual_boundary_allows_jian_pin() {
        let table = natural();
        let expansions = table.expand("y'd");
        assert_eq!(expansions.len(), 1, "{expansions:?}");
        assert_eq!(expansions[0].syllables.len(), 1, "第一段是一个键的简拼");
        assert_eq!(expansions[0].syllables[0].pinyin, "y");
        assert!(expansions[0].syllables[0].partial, "简拼按前缀查");
        assert_eq!(expansions[0].trailing, "d", "末尾那段照旧按半音节算");

        // 简拼也能带辅助码：`yH'd`
        let mut aux = natural();
        aux.auxiliary = true;
        let expansions = aux.expand("yH'd");
        assert_eq!(expansions[0].syllables[0].pinyin, "y");
        assert_eq!(expansions[0].syllables[0].auxiliary, "H");
        assert!(expansions[0].syllables[0].partial);

        // 不分词时还是「两键一个音节」：`ypdo` 两个音节都完整，没有简拼
        let expansions = table.expand("ypdo");
        assert!(
            expansions
                .iter()
                .all(|expansion| expansion.syllables.iter().all(|syllable| !syllable.partial)),
            "{expansions:?}"
        );

        // 那个键没有声母（`a`）时简拼这一支不成立
        assert!(table.expand("a'a").is_empty());
    }

    /// 开了简拼的展开：完整双拼照旧，另外给出全简拼 / 首字全码 + 后续声母 / 前面声母 + 后续全码 / 任意混合；
    /// 声母精确（`z` 不匹配 `zh`），零声母组按表里的完整音节列出。
    #[test]
    fn abbreviations_generate_pure_and_mixed_readings() {
        let table = natural();
        // 严格模式不变
        assert_eq!(
            table.expand_with_abbreviations("ypdo", false).len(),
            table.expand("ypdo").len()
        );
        // `ypdo` 仍是完整 `yun'duo`
        let strict = table.expand_with_abbreviations("ypdo", true);
        assert!(
            strict
                .iter()
                .any(|expansion| expansion.to_pinyin() == "yun'duo"),
            "{:?}",
            strict.iter().map(Expansion::to_pinyin).collect::<Vec<_>>()
        );
        // `nh`：`n` + `h`（全简拼），同时保留完整双拼的 `nang`
        let expansions = table.expand_with_abbreviations("nh", true);
        assert!(expansions.iter().any(|expansion| {
            expansion.syllables.len() == 2
                && expansion.syllables[0].initial
                && expansion.syllables[0].pinyin == "n"
                && expansion.syllables[1].initial
                && expansion.syllables[1].pinyin == "h"
        }));
        assert!(
            expansions
                .iter()
                .any(|expansion| expansion.syllables.len() == 1
                    && expansion.syllables[0].pinyin == "nang")
        );
        // 零声母组：`a` 一键带出 `a` / `ai` / `an` / `ang` / `ao` 整组
        let expansions = table.expand_with_abbreviations("a", true);
        let group = expansions
            .iter()
            .flat_map(|expansion| expansion.syllables.iter())
            .find(|syllable| !syllable.allowed.is_empty())
            .expect("零声母组");
        assert!(group.allowed.contains(&"ai".to_owned()), "{group:?}");
        assert!(group.partial && !group.initial);
        // 展开数量封顶
        assert!(
            table.expand_with_abbreviations("ypdoypdoypdo", true).len()
                <= MAX_ABBREVIATION_ALTERNATIVES
        );
    }

    /// 严格两键解析失败时 fallback：拼不成的键当简拼，下一键重新起音节；手动 `'` 仍是硬边界。
    /// 尾巴解不出声母 / 零声母时不再退回只读前半截的残码切分。
    #[test]
    fn fallback_shifts_past_an_illegal_pair_and_keeps_manual_boundaries() {
        let table = natural();
        assert!(table.expand("ypvmh").is_empty(), "中间 `vm` 拼不成音节");
        let expansions = table.expand_with_abbreviations("ypvmh", true);
        let pinyin: Vec<String> = expansions.iter().map(Expansion::to_pinyin).collect();
        assert!(
            pinyin.iter().any(|text| text == "yun'zh'mang"),
            "{pinyin:?}"
        );

        let expansions = table.expand_with_abbreviations("k'ma", true);
        assert!(
            expansions.iter().any(|expansion| {
                expansion.syllables.len() == 2
                    && expansion.syllables[0].pinyin == "k"
                    && expansion.syllables[0].partial
                    && expansion.syllables[0].initial
                    && expansion.syllables[1].pinyin == "ma"
                    && !expansion.syllables[1].partial
            }),
            "{expansions:?}"
        );

        // 尾巴解不出声母 / 零声母时 `segmentations` 仍保留只读前半截的旧行为（前缀候选）；
        // 引擎排序阶段按 spans 覆盖长度把它排到后面，不让它进完整双拼高优先级。
        let mut without_zero_initials = natural();
        without_zero_initials.zero_initials.clear();
        let expansion = without_zero_initials
            .expand("ypa")
            .into_iter()
            .next()
            .unwrap();
        assert_eq!(expansion.trailing, "a");
        assert_eq!(
            without_zero_initials
                .segmentations(&expansion)
                .iter()
                .map(|segmentation| segmentation.joined("'"))
                .collect::<Vec<_>>(),
            vec!["yun".to_owned()]
        );
    }

    /// Exchange 作用在物理键上，且发生在查表之前。
    #[test]
    fn exchange_swaps_the_physical_keys() {
        let mut table = natural();
        table.exchange = vec![('y', 'z')];
        // 打 `zpdo`：物理 z 被换成 y → yp = yun；do 照旧
        let pinyin: Vec<String> = table
            .expand("zpdo")
            .iter()
            .map(Expansion::to_pinyin)
            .collect();
        assert!(pinyin.contains(&"yun'duo".to_owned()), "{pinyin:?}");
    }

    /// 解不出来就返回空；只剩一个键是「还在打的半个音节」，原样带着。
    #[test]
    fn unparsable_input_is_left_alone() {
        let expansions = natural().expand("y");
        assert_eq!(expansions.len(), 1);
        assert!(expansions[0].syllables.is_empty());
        assert_eq!(expansions[0].trailing, "y");
        assert!(natural().expand("y9").is_empty(), "9 不是键");
        assert!(natural().expand("|").is_empty());
    }

    /// 候选封顶。
    #[test]
    fn alternatives_are_capped() {
        // 每个 `o`（uo/o）都两义，串长了会爆；封顶 9
        let expansions = natural().expand("oooooooo");
        assert!(expansions.len() <= MAX_ALTERNATIVES, "{}", expansions.len());
    }
}

/// 辅助码筛选的判定（`keeps`）单独一套：表用一个小实现顶替。
#[cfg(test)]
mod auxiliary_tests {
    use super::*;
    use std::collections::BTreeMap;

    /// 只够测试用的辅助码表。
    struct Table(BTreeMap<String, Vec<String>>);

    impl Table {
        fn new(entries: &[(&str, &str)]) -> Self {
            let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for (word, code) in entries {
                map.entry((*word).to_owned())
                    .or_default()
                    .push(code.to_uppercase());
            }
            Self(map)
        }
    }

    impl AuxiliaryTable for Table {
        fn codes(&self, word: &str) -> Option<&[String]> {
            self.0.get(word).map(Vec::as_slice)
        }
    }

    /// 一个候选词：词文本 + 这个词每个字敲的辅助码（空串 = 没敲）。
    fn word(text: &str, typed: &[&str]) -> (String, Vec<String>) {
        (
            text.to_owned(),
            typed.iter().map(|code| (*code).to_owned()).collect(),
        )
    }

    /// **逐字对应**：敲了码的每个字都要对上，一个对不上就丢；没敲码的字不参与。
    #[test]
    fn every_typed_code_must_match() {
        let table = Table::new(&[("爱", "PD"), ("情", "XH")]);
        assert!(
            keeps(&[word("爱情", &["PD", "XH"])], &table),
            "两个字都对得上"
        );
        assert!(
            keeps(&[word("爱情", &["PD", ""])], &table),
            "只敲了第一个字，第二个字不参与"
        );
        assert!(
            !keeps(&[word("爱情", &["PD", "QH"])], &table),
            "第二个字对不上 → 丢"
        );
        assert!(
            !keeps(&[word("爱情", &["XH", "XH"])], &table),
            "第一个字对不上 → 丢"
        );
    }

    /// 字号大小写不敏感（用户敲的是大写键，表里可能写成小写）。
    #[test]
    fn codes_are_case_insensitive() {
        let table = Table::new(&[("爱", "pd")]);
        assert!(keeps(&[word("爱", &["PD"])], &table));
    }

    /// 一个字都没敲码的词不参与筛选（敲了别的词也照旧过）。
    #[test]
    fn words_without_any_typed_code_pass() {
        let table = Table::new(&[("爱情", "PDXH")]);
        assert!(keeps(
            &[word("爱情", &["", ""]), word("别的", &["", ""])],
            &table
        ));
        // 敲了码的词照旧按码判：对得上就过
        assert!(keeps(&[word("爱情", &["PD", "XH"])], &table));
    }

    /// 词表里的整条码：敲的码按字连起来是它的**前缀**就过（表里没有这个词就逐字查）。
    #[test]
    fn the_whole_word_code_is_checked_first() {
        let table = Table::new(&[("爱情", "PDXH")]);
        assert!(keeps(&[word("爱情", &["PD", "XH"])], &table), "整条码对上");
        // **敲了一半也算**：`PD` 是 `PDXH` 的前缀，那一位还没敲完，候选照旧在
        assert!(keeps(&[word("爱情", &["PD", ""])], &table), "前半个字的码");
        assert!(keeps(&[word("爱情", &["P", ""])], &table), "只敲了一位");
        // 连起来对不上 → 落到逐字查表；字表里没有这两个字 → 丢
        assert!(!keeps(&[word("爱情", &["PD", "QQ"])], &table));
        assert!(!keeps(&[word("爱情", &["PX", ""])], &table), "敲错的码不认");
    }

    /// 词表里没这个词（或者只写了单字）就逐字查表。
    #[test]
    fn falls_back_to_single_char_entries() {
        let table = Table::new(&[("词", "C"), ("典", "D")]);
        assert!(keeps(&[word("词典", &["C", ""])], &table), "第一个字对上");
        assert!(keeps(&[word("词典", &["", "D"])], &table), "第二个字对上");
        assert!(
            !keeps(&[word("词典", &["D", ""])], &table),
            "字表里对不上就丢"
        );
        assert!(!keeps(&[word("别的", &["C", ""])], &table), "表里没这个字");
    }

    /// 整句（多词）要逐词都过。
    #[test]
    fn every_word_must_pass() {
        let table = Table::new(&[("词", "C"), ("典", "D")]);
        assert!(keeps(&[word("词", &["C"]), word("典", &["D"])], &table));
        assert!(!keeps(&[word("词", &["C"]), word("典", &["X"])], &table));
    }
}
