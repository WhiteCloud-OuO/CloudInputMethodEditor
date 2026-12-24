//! 形码输入（五笔 / 仓颉 / 声笔）：一张「编码 → 文字」的码表。
//!
//! 码表一行 `编码<TAB>文字<TAB>权重`，编码只认方案 [CodeAlphabet] 里的字符（缺省小写 `a`–`z`）、
//! 最长 [`Table::max_code_length`] 位（方案文件里写）。查询是**前缀匹配**：敲 1–4 键都拿已经敲的整串当前缀，
//! 命中所有以它开头的编码；同一个文字会出现在好几个编码下（五笔的一级到三级简码与全码），同一页里只留权重最高的那一条。
//! 候选**单字优先**（单字全排在多字词前），组内再按静态权重排。
//!
//! 形码没有拼音切分、没有整句转换，候选只按静态权重排；码表由平台层从方案目录读出来，
//! Core 不碰文件（与双键拼音的键位表同一条分工）。

use std::collections::HashMap;

mod cangjie;
mod extended;
mod hints;
mod reverse;
mod words;

pub use cangjie::CangjieSentence;
pub(crate) use cangjie::is_basic_cjk_text;
pub(crate) use cangjie::normalize_quick_input;
pub use cangjie::quick_code;
pub use extended::ExtendedTable;
pub use hints::HintTable;
pub use reverse::{ReverseEntry, ReverseTable};
pub use words::{ShapeWord, ShapeWordList};

/// 组合变换：把当前编码按声母切成几段，每段取首选，拼成一个词上屏。
///
/// 对应声笔的 `;` / `'` / Tab / Shift+空格 / Shift+Tab（见 `docs/design/shengbi.md`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShapeCombine {
    /// 分号：两段（一简+一简 / 一简+二简 / 二简+二简 / 二简+三码）。
    Semicolon,
    /// 单引号：两段，优先「一简字 + 二简词」。
    Apostrophe,
    /// Tab：两段，优先「二简词 + 一简 / 二简字」。
    Tab,
    /// Shift+空格：三段，优先三个一简字。
    ShiftSpace,
    /// Shift+Tab：三段，优先「两个一简字 + 一个二简字」。
    ShiftTab,
}

/// 缺省编码字符集：小写 `a`–`z`（五笔）。
pub const DEFAULT_CODE_ALPHABET: &str = "abcdefghijklmnopqrstuvwxyz";

/// 合法编码字符集（声笔要收 `'` / `;` / 数字等）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeAlphabet {
    chars: Box<str>,
}

/// 编码字符集不合法。
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum CodeAlphabetError {
    /// 一个字符都没有。
    #[error("编码字符集不能是空的")]
    Empty,

    /// 含空白、控制字符或非 ASCII 字符。
    #[error("编码字符集只能包含 ASCII 可打印字符，收到 `{0}`")]
    NotPrintable(char),

    /// 含通配位 `*`（通配由查询层生成，不能是正式编码字符）。
    #[error("编码字符集不能包含通配位 `*`")]
    Wildcard,

    /// 同一个字符写了两遍。
    #[error("编码字符集里 `{0}` 重复")]
    Duplicate(char),
}

impl CodeAlphabet {
    /// 校验并建立字符集：ASCII 可打印、不含 `*`、不重复。
    pub fn new(chars: &str) -> Result<Self, CodeAlphabetError> {
        if chars.is_empty() {
            return Err(CodeAlphabetError::Empty);
        }
        let mut seen = [false; 128];
        for c in chars.chars() {
            if c == '*' {
                return Err(CodeAlphabetError::Wildcard);
            }
            if !c.is_ascii_graphic() {
                return Err(CodeAlphabetError::NotPrintable(c));
            }
            let index = c as usize;
            if seen[index] {
                return Err(CodeAlphabetError::Duplicate(c));
            }
            seen[index] = true;
        }
        Ok(Self {
            chars: chars.into(),
        })
    }

    /// 这个字符能不能出现在编码里。
    pub fn accepts(&self, c: char) -> bool {
        c.is_ascii() && self.chars.as_bytes().contains(&(c as u8))
    }

    /// 原始字符集（日志 / 错误信息用）。
    pub fn as_str(&self) -> &str {
        &self.chars
    }
}

impl Default for CodeAlphabet {
    fn default() -> Self {
        Self {
            chars: DEFAULT_CODE_ALPHABET.into(),
        }
    }
}

/// 码表之外的方案行为开关（`scheme.toml` 的 `[Shape]`）；不写时取五笔的缺省。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableOptions {
    /// 合法编码字符集。
    pub alphabet: CodeAlphabet,

    /// 是否启用 `z` 开头的 z 模式 / z 通配。
    pub z_modes: bool,

    /// 是否把 `z` 当通配一位。
    pub wildcard: bool,

    /// 数字键是否优先作为编码（而不是选候选）。
    pub digits_as_code: bool,

    /// 形码 V 模式是否接 `v#` / `v@`。
    pub name_plate: bool,

    /// 形码 V 模式的日期 / 时间是否用拼音 `rq` / `sj` / `xq` / `xz`（声笔）。
    pub pinyin_v_mode_shortcuts: bool,

    /// 是否启用五笔的长码缩写（输入码超过 4 个字母时只敲前 3 + 最后一个字母）。
    /// 这是五笔方案的功能，缺省关；五笔的 `scheme.toml` 显式打开。
    pub phrase_abbreviation: bool,

    /// 即时顶功：当前码长等于这些值时，下一声母键把首选顶上屏（飞单 `[2,3,4]`）。
    pub top_immediate: Vec<usize>,

    /// 延迟顶：`42` 表示第 4 码顶前 2 码（飞天）。
    pub top_delayed: bool,

    /// 4 码时是否总是查 extended 表（飞天）；飞单只在有 Uppercase 时查。
    pub extended_always: bool,

    /// 是否生成「数选」提示候选（飞天增强模式；飞单不生成）。
    pub numeric_hints: bool,

    /// 词组过滤强度（3–6，0 = 不过滤）：二字 / 三字词的各字码长之和不超过它时，
    /// 还没敲全的词组不显示（飞天 4、飞单 6）。
    pub filter_strength: u8,

    /// 前缀候选是否按文字去重（五笔 / 声笔 `true`；仓颉 `false`，同一字多码全部保留）。
    pub candidate_dedup: bool,

    /// 是否启用仓颉方案（标准 / 速成共用：单字多码索引、扩展区过滤、简繁原字形保留与造词）。
    pub cangjie: bool,

    /// 仓颉是否按速成（首尾码）方式编码（`PhraseEncoding = "quick5"`）：造词码按每字首尾码拼接，
    /// 单码字用 `'` 分隔；输入里的 `;` / `'` 也当分隔符处理。`cangjie` 为假时无意义。
    pub cangjie_quick: bool,

    /// 仓颉连续输入无前缀命中时，是否自动按单字码切分组成整句候选。
    pub cangjie_sentence: bool,
}

impl Default for TableOptions {
    fn default() -> Self {
        Self {
            alphabet: CodeAlphabet::default(),
            z_modes: true,
            wildcard: true,
            digits_as_code: false,
            name_plate: true,
            pinyin_v_mode_shortcuts: false,
            phrase_abbreviation: false,
            top_immediate: Vec::new(),
            top_delayed: false,
            extended_always: false,
            numeric_hints: false,
            filter_strength: 0,
            candidate_dedup: true,
            cangjie: false,
            cangjie_quick: false,
            cangjie_sentence: false,
        }
    }
}

impl TableOptions {
    /// 五笔的缺省：`a-z`、z 模式 / 通配、无数字编码、接取名 / 车牌、长码缩写开。
    fn wubi() -> Self {
        Self {
            phrase_abbreviation: true,
            ..Self::default()
        }
    }
}

/// 一次查询最多回多少条候选：一两个键的前缀能命中几千条，收窄到前几百条足够翻好几页。
pub const MAX_CANDIDATES: usize = 500;

/// 码表里的一条。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// 完整编码（小写 `a`–`z`，1–[`Table::max_code_length`] 位）。
    pub code: Box<str>,

    /// 上屏文字：单字或词组。
    pub text: Box<str>,

    /// 静态权重，越大越靠前。
    pub weight: u32,

    /// 源文件里的行序：权重相同的条目按上游词库的顺序排。
    order: u32,
}

impl Entry {
    /// 多字词（`true`）还是单字（`false`）。候选排序里单字优先。
    fn is_word(&self) -> bool {
        self.text.chars().nth(1).is_some()
    }
}

/// 一张形码码表。条目按编码升序、同一编码内按权重降序排好，前缀查询靠二分定位。
#[derive(Debug, Default)]
pub struct Table {
    entries: Vec<Entry>,

    max_code_length: usize,

    /// 方案行为开关（编码字符集、z 模式、数字编码等）。
    options: TableOptions,

    /// 文字 → 代表它的那条「完整码」在 `entries` 里的下标（z 模式反查用：
    /// 同一个字有简码与全码时优先给最长的完整码）。
    by_text: HashMap<Box<str>, usize>,

    /// 一级简码：键 → 字（`g` → 一）。方案目录里一张单独的 `level1.tsv`，没有就是空表。
    level_one: HashMap<char, Box<str>>,

    /// 单字的最短编码长度（构词码长，至少 2）：过滤强度按各字之和算。
    char_lens: HashMap<Box<str>, u8>,

    /// 仓颉方案的附加索引（单字多码与尾锚）；非仓颉方案为 `None`。
    cangjie: Option<cangjie::CangjieData>,
}

impl Table {
    /// 解析码表（缺省编码字符集 `a`–`z`）。`#` 开头的注释行与空行忽略；格式不对的行跳过，
    /// 原因收在返回的第二个值里。
    pub fn parse(source: &str, max_code_length: usize) -> (Self, Vec<String>) {
        Self::parse_with_options(source, max_code_length, TableOptions::wubi())
    }

    /// 解析码表，指定合法编码字符集，其余行为取五笔缺省。
    pub fn parse_with_alphabet(
        source: &str,
        max_code_length: usize,
        alphabet: CodeAlphabet,
    ) -> (Self, Vec<String>) {
        Self::parse_with_options(
            source,
            max_code_length,
            TableOptions {
                alphabet,
                ..TableOptions::wubi()
            },
        )
    }

    /// 解析码表，指定全部方案行为开关。`max_code_length` 取方案文件的 `MaxCodeLength`（五笔 4），
    /// 超过它的编码按写错处理，免得一条 5 位的怪编码让前缀查询多出一层。
    pub fn parse_with_options(
        source: &str,
        max_code_length: usize,
        options: TableOptions,
    ) -> (Self, Vec<String>) {
        let max_code_length = max_code_length.max(1);
        let mut entries: Vec<Entry> = Vec::new();
        let mut problems = Vec::new();
        for (index, raw) in source.lines().enumerate() {
            let line = raw.trim().trim_start_matches('\u{feff}');
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut fields = line.split('\t');
            let code = fields.next().map(str::trim).unwrap_or_default();
            let text = fields.next().map(str::trim).unwrap_or_default();
            if !is_valid_code(code, max_code_length, &options.alphabet) {
                problems.push(format!(
                    "第 {} 行：编码 `{code}` 只认 `{}`、1–{max_code_length} 位，已跳过",
                    index + 1,
                    options.alphabet.as_str()
                ));
                continue;
            }
            if text.is_empty() {
                problems.push(format!("第 {} 行：没有文字，已跳过", index + 1));
                continue;
            }
            let weight = match fields.next().map(str::trim) {
                Some(value) if !value.is_empty() => match value.parse::<u32>() {
                    Ok(weight) => weight,
                    Err(_) => {
                        problems.push(format!(
                            "第 {} 行：权重 `{value}` 不是非负整数，已跳过",
                            index + 1
                        ));
                        continue;
                    }
                },
                _ => 1,
            };
            entries.push(Entry {
                code: code.into(),
                text: text.into(),
                weight,
                order: entries.len() as u32,
            });
        }
        // 编码升序；同一编码内权重降序；权重相同保持源文件顺序（`order` 唯一，排序稳定）
        entries.sort_by(|left, right| {
            left.code
                .cmp(&right.code)
                .then_with(|| right.weight.cmp(&left.weight))
                .then_with(|| left.order.cmp(&right.order))
        });
        // z 模式反查：同一个文字在简码与全码下都有时，挑最长的那条完整码
        let mut by_text: HashMap<Box<str>, usize> = HashMap::new();
        for (index, entry) in entries.iter().enumerate() {
            match by_text.get(entry.text.as_ref()) {
                Some(&chosen) if !better_full_code(&entries[index], &entries[chosen]) => {}
                _ => {
                    by_text.insert(entry.text.clone(), index);
                }
            }
        }
        // 构词码长：单字最短的纯字母编码长度，至少 2（一简字组词也要两码）。
        let mut char_lens: HashMap<Box<str>, u8> = HashMap::new();
        for entry in &entries {
            if entry.text.chars().count() != 1
                || !entry.code.chars().all(|c| c.is_ascii_lowercase())
            {
                continue;
            }
            let length = entry.code.len().clamp(2, 4) as u8;
            char_lens
                .entry(entry.text.clone())
                .and_modify(|current| *current = (*current).min(length))
                .or_insert(length);
        }
        let cangjie = options
            .cangjie
            .then(|| cangjie::CangjieData::from_entries(&entries));
        (
            Self {
                entries,
                max_code_length,
                options,
                by_text,
                level_one: HashMap::new(),
                char_lens,
                cangjie,
            },
            problems,
        )
    }

    /// 读一级简码表：一行 `键<TAB>字`（`g → 一`），`#` 注释与空行忽略。格式不对的行跳过并返回原因。
    ///
    /// 一级简码表是**方案自己的数据**（五笔 25 个键，z 不占），不混进码表：码表里的一键编码
    /// 未必就是一级简码，两级数据各管各的。重复写同一个键时后写的顶上。
    pub fn load_level_one(&mut self, source: &str) -> Vec<String> {
        let mut problems = Vec::new();
        for (index, raw) in source.lines().enumerate() {
            let line = raw.trim().trim_start_matches('\u{feff}');
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut fields = line.split('\t');
            let key = fields.next().map(str::trim).unwrap_or_default();
            let text = fields.next().map(str::trim).unwrap_or_default();
            let mut chars = key.chars();
            let (Some(key), None) = (chars.next(), chars.next()) else {
                problems.push(format!(
                    "第 {} 行：一级简码的键要正好一个字符，已跳过",
                    index + 1
                ));
                continue;
            };
            if !key.is_ascii_lowercase() || key == 'z' {
                problems.push(format!(
                    "第 {} 行：一级简码的键 `{key}` 只认小写 a–y（z 是通配键），已跳过",
                    index + 1
                ));
                continue;
            }
            if text.is_empty() {
                problems.push(format!("第 {} 行：一级简码没有字，已跳过", index + 1));
                continue;
            }
            self.level_one.insert(key, text.into());
        }
        problems
    }

    /// 键 `key` 的一级简码（没有就是 `None`）。
    pub fn level_one(&self, key: char) -> Option<&str> {
        self.level_one.get(&key).map(Box::as_ref)
    }

    /// 文字的代表性完整码（z 模式反查用）：同一文字有多个编码时取最长的，长度相同取权重高的。
    pub fn code_of(&self, text: &str) -> Option<&str> {
        self.by_text
            .get(text)
            .map(|&index| self.entries[index].code.as_ref())
    }

    /// 按五笔词组规则给一段文字编码：二字词各取前两码、三字词 1+1+2、四字词各取一码、
    /// 五字及以上取前三字 + 末字的第一码；单字取它自己的完整码。
    ///
    /// 任一个字在码表里没有编码就返回 `None`（无法凭空造码）。已经存在于码表里的词不在这里查，
    /// 调用方要先用 [`Self::code_of`] 判断。
    pub fn word_code(&self, text: &str) -> Option<String> {
        let codes: Vec<String> = text
            .chars()
            .map(|c| self.code_of(&c.to_string()).map(str::to_owned))
            .collect::<Option<_>>()?;
        let take =
            |code: &str, count: usize| -> String { code.chars().take(count).collect::<String>() };
        let code = match codes.len() {
            0 => return None,
            1 => codes[0].clone(),
            2 => format!("{}{}", take(&codes[0], 2), take(&codes[1], 2)),
            3 => format!(
                "{}{}{}",
                take(&codes[0], 1),
                take(&codes[1], 1),
                take(&codes[2], 2)
            ),
            4 => codes.iter().map(|code| take(code, 1)).collect::<String>(),
            _ => {
                let last = codes.len() - 1;
                format!(
                    "{}{}{}{}",
                    take(&codes[0], 1),
                    take(&codes[1], 1),
                    take(&codes[2], 1),
                    take(&codes[last], 1)
                )
            }
        };
        (!code.is_empty()).then_some(code)
    }

    /// 码表条数。
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 方案文件里的最长编码长度。
    pub fn max_code_length(&self) -> usize {
        self.max_code_length
    }

    /// 合法编码字符集。
    pub fn alphabet(&self) -> &CodeAlphabet {
        &self.options.alphabet
    }

    /// 是否启用 `z` 开头的 z 模式 / z 通配。
    pub fn z_modes(&self) -> bool {
        self.options.z_modes
    }

    /// 是否把 `z` 当通配一位。
    pub fn wildcard(&self) -> bool {
        self.options.wildcard
    }

    /// 数字键是否优先作为编码。
    pub fn digits_as_code(&self) -> bool {
        self.options.digits_as_code
    }

    /// 是否支持逐字特殊输入模式（五笔这类固定 4 码、启用 `z` 模式 / 通配的方案；声笔不支持）。
    pub fn supports_special_input(&self) -> bool {
        self.max_code_length == 4
            && !self.options.digits_as_code
            && self.options.z_modes
            && self.options.wildcard
    }

    /// 形码 V 模式是否接 `v#` / `v@`。
    pub fn name_plate(&self) -> bool {
        self.options.name_plate
    }

    /// 形码 V 模式的日期 / 时间是否用拼音 `rq` / `sj` / `xq` / `xz`。
    pub fn pinyin_v_mode_shortcuts(&self) -> bool {
        self.options.pinyin_v_mode_shortcuts
    }

    /// 是否启用五笔的长码缩写。
    pub fn phrase_abbreviation(&self) -> bool {
        self.options.phrase_abbreviation
    }

    /// 当前码长是否触发即时顶功。
    pub fn tops_immediately(&self, length: usize) -> bool {
        self.options.top_immediate.contains(&length)
    }

    /// 是否启用 42 延迟顶（第 4 码顶前 2 码）。
    pub fn tops_delayed(&self) -> bool {
        self.options.top_delayed
    }

    /// 4 码时是否总是查 extended 表。
    pub fn extended_always(&self) -> bool {
        self.options.extended_always
    }

    /// 是否生成「数选」提示候选（飞天增强模式）。
    pub fn numeric_hints(&self) -> bool {
        self.options.numeric_hints
    }

    /// 词组过滤强度（0 = 不过滤）。
    pub fn filter_strength(&self) -> u8 {
        self.options.filter_strength
    }

    /// 前缀候选是否按文字去重。
    pub fn candidate_dedup(&self) -> bool {
        self.options.candidate_dedup
    }

    /// 是否是仓颉方案（标准仓颉或速成仓颉，启用自动造词 / 组句与仓颉家族行为）。
    pub fn cangjie(&self) -> bool {
        self.options.cangjie
    }

    /// 是否是速成仓颉（首尾码）模式。
    pub fn cangjie_quick(&self) -> bool {
        self.options.cangjie && self.options.cangjie_quick
    }

    /// 是否启用仓颉连续输入自动组句。
    pub fn cangjie_sentence(&self) -> bool {
        self.options.cangjie_sentence
    }

    /// 这个词组是否要按过滤强度隐藏。
    ///
    /// 只看**还没敲全**的二字 / 三字词：各字的构词码长之和不超过强度时不出。
    /// 任意一个字没有码长数据就保守地不过滤。
    pub fn filters_phrase(&self, entry: &Entry, input_len: usize) -> bool {
        let strength = self.options.filter_strength;
        if strength == 0 || entry.code.len() <= input_len {
            return false;
        }
        let mut count = 0usize;
        let mut sum = 0usize;
        for character in entry.text.chars() {
            let key = character.to_string();
            let Some(&length) = self.char_lens.get(key.as_str()) else {
                return false;
            };
            count += 1;
            sum += usize::from(length);
        }
        (2..=3).contains(&count) && sum <= usize::from(strength)
    }

    /// 编码**正好等于** `code` 的条目（重码按码表顺序）。
    pub fn exact(&self, code: &str) -> &[Entry] {
        let start = self
            .entries
            .partition_point(|entry| entry.code.as_ref() < code);
        let length = self.entries[start..]
            .iter()
            .take_while(|entry| entry.code.as_ref() == code)
            .count();
        &self.entries[start..start + length]
    }

    /// 编码符合 `pattern` 的候选，按权重降序排、最多 `limit` 条。
    ///
    /// `pattern` 里 `*` 是**通配一位**（用户敲的 `z`）：`fc*s` 命中 `fccs` / `fcis` 这些以 `fc` 开头、
    /// 第四位是 `s` 的编码；没有 `*` 时就是普通前缀匹配。同一个文字在好几个编码下命中时只留一条：
    /// 优先权重高的，权重相同时取源文件里靠前的（五笔的一级简码通常排在前面）。
    pub fn candidates(&self, pattern: &str, limit: usize) -> Vec<&Entry> {
        self.candidates_filtered(pattern, limit, |_| true)
    }

    /// 同 [`Self::candidates`]，但只保留 `keep(text)` 为真的条目（仓颉关闭扩展区时只留基本区）。
    pub fn candidates_filtered<'a>(
        &'a self,
        pattern: &str,
        limit: usize,
        keep: impl Fn(&str) -> bool,
    ) -> Vec<&'a Entry> {
        if pattern.is_empty() || limit == 0 {
            return Vec::new();
        }
        // `*` 之前的固定前缀：这一段的编码是连续的，二分定位后再逐个对通配位
        let prefix_len = pattern.bytes().take_while(|byte| *byte != b'*').count();
        let prefix = &pattern[..prefix_len];
        let start = self
            .entries
            .partition_point(|entry| entry.code.as_ref() < prefix);
        let mut chosen: Vec<usize> = if self.options.candidate_dedup {
            // 文字 → 选中的条目下标
            let mut best: HashMap<&str, usize> = HashMap::new();
            for (offset, entry) in self.entries[start..].iter().enumerate() {
                if !entry.code.starts_with(prefix) {
                    break;
                }
                if !matches_pattern(&entry.code, pattern) || !keep(&entry.text) {
                    continue;
                }
                let index = start + offset;
                match best.get(entry.text.as_ref()) {
                    Some(&chosen) if !self.better(index, chosen) => {}
                    _ => {
                        best.insert(entry.text.as_ref(), index);
                    }
                }
            }
            best.into_values().collect()
        } else {
            let mut all = Vec::new();
            for (offset, entry) in self.entries[start..].iter().enumerate() {
                if !entry.code.starts_with(prefix) {
                    break;
                }
                if matches_pattern(&entry.code, pattern) && keep(&entry.text) {
                    all.push(start + offset);
                }
            }
            all
        };
        // 速成码只有 1–2 码：敲完一个码时先出精确命中，再出把当前串当前缀的更长的码 / 短语。
        let quick_exact = self.options.cangjie_quick && !has_wildcard_pattern(pattern);
        chosen.sort_by(|&left, &right| {
            let left = &self.entries[left];
            let right = &self.entries[right];
            // 五笔单字优先：单字排在多字词前，组内再按权重 / 编码长度 / 源文件顺序
            left.is_word()
                .cmp(&right.is_word())
                .then_with(|| {
                    if quick_exact {
                        (right.code.as_ref() == pattern).cmp(&(left.code.as_ref() == pattern))
                    } else {
                        std::cmp::Ordering::Equal
                    }
                })
                .then_with(|| right.weight.cmp(&left.weight))
                .then_with(|| left.code.len().cmp(&right.code.len()))
                .then_with(|| left.order.cmp(&right.order))
        });
        chosen.truncate(limit);
        chosen
            .into_iter()
            .map(|index| &self.entries[index])
            .collect()
    }

    /// 条目 `candidate` 是否比已经选中的 `chosen` 更适合代表这个文字：权重高者优先，
    /// 权重相同取源文件里靠前的。
    fn better(&self, candidate: usize, chosen: usize) -> bool {
        let candidate = &self.entries[candidate];
        let chosen = &self.entries[chosen];
        if candidate.weight != chosen.weight {
            candidate.weight > chosen.weight
        } else {
            candidate.order < chosen.order
        }
    }
}

/// 编码字符都来自 `alphabet`，长度 1 到 `max_code_length`。
fn is_valid_code(code: &str, max_code_length: usize, alphabet: &CodeAlphabet) -> bool {
    !code.is_empty() && code.len() <= max_code_length && code.chars().all(|c| alphabet.accepts(c))
}

fn has_wildcard_pattern(pattern: &str) -> bool {
    pattern.bytes().any(|byte| byte == b'*')
}

/// `code` 的前 `pattern.len()` 位是否符合 `pattern`（`*` 任意一位）。编码比模式短就不算命中。
fn matches_pattern(code: &str, pattern: &str) -> bool {
    if code.len() < pattern.len() {
        return false;
    }
    code.bytes()
        .zip(pattern.bytes())
        .all(|(code, pattern)| pattern == b'*' || code == pattern)
}

/// z 模式反查挑完整码：编码长的优先，长度相同取权重高的，再相同取源文件靠前的。
fn better_full_code(candidate: &Entry, chosen: &Entry) -> bool {
    candidate
        .code
        .len()
        .cmp(&chosen.code.len())
        .then_with(|| candidate.weight.cmp(&chosen.weight))
        .then_with(|| chosen.order.cmp(&candidate.order))
        .is_gt()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
# 注释行
a\t工\t20
a\t戈\t10
aa\t式\t20
aaa\t工\t10
aaaa\t工\t20
aaaa\t恭恭敬敬\t10
ggll\t一\t20
rqyy\t的\t30
rqyy\t换句话说\t20
";

    fn table() -> Table {
        Table::parse(SAMPLE, 4).0
    }

    fn texts(entries: Vec<&Entry>) -> Vec<&str> {
        entries
            .into_iter()
            .map(|entry| entry.text.as_ref())
            .collect()
    }

    #[test]
    fn the_table_is_sorted_by_code_and_weight() {
        let table = table();
        assert_eq!(table.len(), 9);
        assert_eq!(table.max_code_length(), 4);
        let codes: Vec<&str> = table.entries.iter().map(|entry| &*entry.code).collect();
        let mut sorted = codes.clone();
        sorted.sort_unstable();
        assert_eq!(codes, sorted);
        let aaaa: Vec<u32> = table
            .entries
            .iter()
            .filter(|entry| entry.code.as_ref() == "aaaa")
            .map(|entry| entry.weight)
            .collect();
        assert_eq!(aaaa, [20, 10], "同一编码内按权重降序");
    }

    #[test]
    fn a_prefix_matches_every_code_that_starts_with_it() {
        let table = table();
        // 一键 `a`：a / aa / aaa / aaaa 全算；工 在三个编码下出现，只留权重最高的那条
        assert_eq!(
            texts(table.candidates("a", 10)),
            ["工", "式", "戈", "恭恭敬敬"]
        );
        // 三键 `aaa`：aaa 与 aaaa；工 取权重 20 的那条（aaaa）
        let candidates = table.candidates("aaa", 10);
        assert_eq!(texts(candidates.clone()), ["工", "恭恭敬敬"]);
        assert_eq!(candidates[0].code.as_ref(), "aaaa");
        // 四键是完整码：只命中 aaaa
        assert_eq!(texts(table.candidates("aaaa", 10)), ["工", "恭恭敬敬"]);
        // 一码多词的按权重排：的 30 在 换句话说 20 前面
        assert_eq!(texts(table.candidates("rqyy", 10)), ["的", "换句话说"]);
    }

    #[test]
    fn candidates_are_capped_and_unmatched_prefixes_are_empty() {
        let table = table();
        assert_eq!(table.candidates("a", 1).len(), 1);
        assert!(table.candidates("zzzz", 10).is_empty());
        assert!(table.candidates("", 10).is_empty(), "空前缀不查");
        assert!(table.candidates("a", 0).is_empty());
    }

    #[test]
    fn single_characters_come_before_phrases_even_with_lower_weight() {
        let (table, _) = Table::parse("aa\t工\t10\naa\t词语\t99\na\t一\t10\n", 4);
        assert_eq!(texts(table.candidates("aa", 10)), ["工", "词语"]);
        assert_eq!(texts(table.candidates("a", 10)), ["一", "工", "词语"]);
    }

    #[test]
    fn malformed_lines_are_skipped_with_a_reason() {
        let source = "\
A\t大写编码
aaaaa\t太长的编码
ab\t
ab\t文本\t不是数字
ab\t文本\t5
";
        let (table, problems) = Table::parse(source, 4);
        assert_eq!(table.len(), 1);
        assert_eq!(problems.len(), 4, "{problems:?}");
        assert_eq!(texts(table.candidates("ab", 10)), ["文本"]);
    }

    #[test]
    fn a_bom_and_crlf_do_not_break_the_first_line() {
        let source = "\u{feff}a\t工\t20\r\n";
        let (table, problems) = Table::parse(source, 4);
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(texts(table.candidates("a", 10)), ["工"]);
    }

    #[test]
    fn a_wildcard_matches_exactly_one_letter() {
        let table = table();
        // `*` 是一位通配：`g*ll` 命中 ggll，`g*` 命中所有以 g 开头的编码
        assert_eq!(texts(table.candidates("g*ll", 10)), ["一"]);
        assert_eq!(texts(table.candidates("rq*", 10)), ["的", "换句话说"]);
        // 模式比编码短时仍按前缀算；模式比编码长就不命中
        assert_eq!(texts(table.candidates("aaa*", 10)), ["工", "恭恭敬敬"]);
        assert!(table.candidates("gglll", 10).is_empty());
        assert!(table.candidates("g*zz", 10).is_empty());
    }

    #[test]
    fn reverse_lookup_prefers_the_longest_full_code() {
        let table = table();
        // 工 有 a / aaa / aaaa 三条，z 模式反查要给完整码
        assert_eq!(table.code_of("工"), Some("aaaa"));
        assert_eq!(table.code_of("一"), Some("ggll"));
        assert_eq!(table.code_of("的"), Some("rqyy"));
        assert_eq!(table.code_of("查无此词"), None);
    }

    #[test]
    fn level_one_lines_are_loaded_and_validated() {
        let mut table = table();
        let problems = table.load_level_one("\u{feff}g\t一\r\nf\t地\n# 注释\nz\t坏\nGG\t坏\nh\t\n");
        assert_eq!(problems.len(), 3, "{problems:?}");
        assert_eq!(table.level_one('g'), Some("一"));
        assert_eq!(table.level_one('f'), Some("地"));
        assert_eq!(table.level_one('z'), None, "z 不占一级简码");
    }

    #[test]
    fn code_alphabet_validates_characters() {
        assert_eq!(CodeAlphabet::new(""), Err(CodeAlphabetError::Empty));
        assert_eq!(
            CodeAlphabet::new("ab*"),
            Err(CodeAlphabetError::Wildcard),
            "通配位不能是正式编码字符"
        );
        assert_eq!(
            CodeAlphabet::new("a b"),
            Err(CodeAlphabetError::NotPrintable(' '))
        );
        assert_eq!(
            CodeAlphabet::new("aé"),
            Err(CodeAlphabetError::NotPrintable('é'))
        );
        assert_eq!(
            CodeAlphabet::new("aba"),
            Err(CodeAlphabetError::Duplicate('a'))
        );
        let alphabet = CodeAlphabet::new("ab';,./0123456789").unwrap();
        assert!(alphabet.accepts(';'));
        assert!(alphabet.accepts('0'));
        assert!(!alphabet.accepts('z'));
    }

    #[test]
    fn custom_alphabet_parses_and_queries_symbol_codes() {
        let alphabet = CodeAlphabet::new("ab';,./0123456789").unwrap();
        let source = "\
b'\t巴\t1
b'a\t边缘\t1
b,\t百\t1
b,aa\t班级\t1
0\t零\t1
";
        let (table, problems) = Table::parse_with_alphabet(source, 4, alphabet);
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(
            texts(table.candidates("b", 10)),
            ["巴", "百", "边缘", "班级"]
        );
        assert_eq!(texts(table.candidates("b'", 10)), ["巴", "边缘"]);
        assert_eq!(texts(table.candidates("b,", 10)), ["百", "班级"]);
        assert_eq!(texts(table.candidates("0", 10)), ["零"]);
    }

    #[test]
    fn default_alphabet_rejects_symbol_codes() {
        let (table, problems) = Table::parse("b'\t巴\t1\nb,\t百\t1\n", 4);
        assert!(table.is_empty());
        assert_eq!(problems.len(), 2, "{problems:?}");
    }
}
