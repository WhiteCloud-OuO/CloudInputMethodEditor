mod db;
mod word_bank;

pub use word_bank::{DictDb, WORD_BANK_FILE};

use std::ops::Range;
use std::path::Path;

use cloudime_format::{Container, Kind, Metadata, Table, Text};
use zerocopy::{FromBytes, Immutable, IntoBytes, KnownLayout};

use crate::error::DictionaryError;
use crate::matching::Match;
use crate::pattern::{SyllablePattern, canonical_syllable};

/// 收窄到多小的区间就改成逐键比对。
const LINEAR_SCAN_LIMIT: usize = 48;

/// 一次查询的收窄上限：每个键最多取几条、只收不超过几个音节的键。
#[derive(Debug, Clone, Copy)]
struct LookupLimit {
    /// 每个命中键最多取几条（键内按词频降序）。
    per_key: usize,

    /// 键的音节数上限；`usize::MAX` 表示不限。
    max_syllables: usize,
}

impl LookupLimit {
    /// 不限。
    const ALL: Self = Self {
        per_key: usize::MAX,
        max_syllables: usize::MAX,
    };

    fn mode(self, exact_only: bool) -> LookupMode {
        LookupMode {
            exact_only,
            limit: self,
        }
    }
}

/// 一次查询的模式：是否只要正好覆盖的词，以及收窄上限。
#[derive(Debug, Clone, Copy)]
struct LookupMode {
    exact_only: bool,
    limit: LookupLimit,
}

/// `.qj` 里的分节：词文本 arena、拼音键 arena、键索引、词目。
const TEXT_TAG: [u8; 4] = *b"TEXT";
const KEYS_TAG: [u8; 4] = *b"KEYS";
const INDEX_TAG: [u8; 4] = *b"INDX";
const SLOTS_TAG: [u8; 4] = *b"SLOT";

/// 一条词目：词文本在 arena 里的位置与词频。12 字节、无填充，原样落盘。
#[derive(Debug, Clone, Copy, FromBytes, IntoBytes, Immutable, KnownLayout)]
#[repr(C)]
struct Slot {
    /// 在 `Dictionary::texts` 里的字节偏移。
    text_start: u32,

    /// 静态词频。
    frequency: u32,

    /// 字节长度。
    text_len: u16,

    /// 对齐用，全零。
    reserved: u16,
}

/// 一个拼音键（如 `kai fa`）及其下的词目范围。16 字节、无填充，原样落盘。
#[derive(Debug, Clone, Copy, FromBytes, IntoBytes, Immutable, KnownLayout)]
#[repr(C)]
struct KeyIndex {
    /// 在 `Dictionary::keys` 里的字节偏移。
    key_start: u32,

    /// 在 `Dictionary::slots` 里的起始下标。
    first_slot: u32,

    /// 词目个数（同音词）。
    slot_count: u32,

    /// 字节长度。
    key_len: u16,

    /// 对齐用，全零。
    reserved: u16,
}

/// 解析阶段的临时行，排序后才归并成 `KeyIndex` + `Slot`。
#[derive(Debug, Clone, Copy)]
struct Row {
    key_start: u32,
    key_len: u16,
    slot: Slot,
}

/// 内存词库。从 TSV 解析时四段数据是自己的，从 `.qj` 打开时是映射文件里的，查询代码不区分。
#[derive(Debug, Default)]
pub struct Dictionary {
    /// 所有词文本首尾相接。
    texts: Text,

    /// 所有拼音键首尾相接（同音词共用一个键）。
    keys: Text,

    /// 按键的字节序升序排列。
    index: Table<KeyIndex>,

    /// 中英混杂词（键里含逐字母拆开的单个字母，如 `疯狂diss` 的 `feng kuang d i s s`）；
    /// 这些键不按拼音音节切分，查询时按原始输入逐字母直接对齐（见 [`Self::lookup_mixed`]）。
    mixed: Vec<KeyIndex>,

    /// 与 `index` 同序；同一个键下按词频降序。
    slots: Table<Slot>,

    /// 全部词频之和，整句转换把词频归一化成概率时用。
    total_frequency: u64,

    /// `.qj` 里的来历（名称、许可证、署名）；TSV 解析的没有。
    metadata: Option<Metadata>,
}

impl Dictionary {
    pub fn parse(source: &str) -> Result<Self, DictionaryError> {
        let mut texts = String::new();
        let mut keys = String::new();
        let mut rows: Vec<Row> = Vec::new();
        for (index, raw) in source.lines().enumerate() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let number = index + 1;
            let mut fields = line.split('\t');
            let text = fields
                .next()
                .filter(|s| !s.is_empty())
                .ok_or(DictionaryError::Line {
                    line: number,
                    reason: "missing word",
                })?;
            let pinyin = fields
                .next()
                .filter(|s| !s.is_empty())
                .ok_or(DictionaryError::Line {
                    line: number,
                    reason: "missing pinyin",
                })?;
            let frequency = fields
                .next()
                .map(|s| s.trim().parse::<u32>())
                .transpose()
                .map_err(|_| DictionaryError::Line {
                    line: number,
                    reason: "frequency is not a non-negative integer",
                })?
                .unwrap_or(1);
            let text_len = u16::try_from(text.len()).map_err(|_| DictionaryError::Line {
                line: number,
                reason: "word too long",
            })?;
            let key_len = u16::try_from(pinyin.len()).map_err(|_| DictionaryError::Line {
                line: number,
                reason: "pinyin too long",
            })?;
            rows.push(Row {
                key_start: keys.len() as u32,
                key_len,
                slot: Slot {
                    text_start: texts.len() as u32,
                    frequency,
                    text_len,
                    reserved: 0,
                },
            });
            texts.push_str(text);
            // 规范化：音节之间恰好一个空格
            let mut first = true;
            for syllable in pinyin.split_whitespace() {
                if !first {
                    keys.push(' ');
                }
                keys.push_str(canonical_syllable(syllable));
                first = false;
            }
            let actual = keys.len() as u32 - rows.last().unwrap().key_start;
            rows.last_mut().unwrap().key_len = actual as u16;
        }
        Ok(Self::assemble(texts, keys, rows))
    }

    /// 从已拆好的 `(词, 拼音, 词频)` 建库：SQLite 存档按语言分流后走它。
    /// 拼音逐音节规范化（`lue` → `lve`），词与拼音各自不能超过 arena 的长度上限。
    pub(crate) fn from_entries(
        entries: impl IntoIterator<Item = (String, String, u32)>,
    ) -> Result<Self, DictionaryError> {
        let mut texts = String::new();
        let mut keys = String::new();
        let mut rows: Vec<Row> = Vec::new();
        for (text, pinyin, frequency) in entries {
            if text.is_empty() {
                return Err(DictionaryError::Corrupt("empty word text"));
            }
            let text_start = u32::try_from(texts.len())
                .map_err(|_| DictionaryError::Corrupt("text arena too large"))?;
            let text_len =
                u16::try_from(text.len()).map_err(|_| DictionaryError::Corrupt("word too long"))?;
            let key_start = u32::try_from(keys.len())
                .map_err(|_| DictionaryError::Corrupt("key arena too large"))?;
            let mut first = true;
            for syllable in pinyin.split_whitespace() {
                if !first {
                    keys.push(' ');
                }
                keys.push_str(canonical_syllable(syllable));
                first = false;
            }
            let key_len = u16::try_from(keys.len() - key_start as usize)
                .map_err(|_| DictionaryError::Corrupt("pinyin too long"))?;
            texts.push_str(&text);
            rows.push(Row {
                key_start,
                key_len,
                slot: Slot {
                    text_start,
                    frequency,
                    text_len,
                    reserved: 0,
                },
            });
        }
        Ok(Self::assemble(texts, keys, rows))
    }

    /// 按键排序、同键归并。
    fn assemble(texts: String, keys: String, mut rows: Vec<Row>) -> Self {
        let key_of = |row: &Row| {
            &keys[row.key_start as usize..row.key_start as usize + row.key_len as usize]
        };
        rows.sort_by(|a, b| {
            key_of(a)
                .cmp(key_of(b))
                .then_with(|| b.slot.frequency.cmp(&a.slot.frequency))
        });
        let mut index: Vec<KeyIndex> = Vec::new();
        let mut slots: Vec<Slot> = Vec::with_capacity(rows.len());
        for row in &rows {
            match index.last_mut() {
                Some(last)
                    if key_of(row)
                        == &keys[last.key_start as usize
                            ..last.key_start as usize + last.key_len as usize] =>
                {
                    last.slot_count += 1;
                }
                _ => index.push(KeyIndex {
                    key_start: row.key_start,
                    first_slot: slots.len() as u32,
                    slot_count: 1,
                    key_len: row.key_len,
                    reserved: 0,
                }),
            }
            slots.push(row.slot);
        }
        let total_frequency = slots.iter().map(|s| u64::from(s.frequency)).sum();
        tracing::debug!(entries = slots.len(), keys = index.len(), "词库加载完成");
        let mut dictionary = Self {
            texts: Text::Owned(texts),
            keys: Text::Owned(keys),
            index: Table::Owned(index),
            mixed: Vec::new(),
            slots: Table::Owned(slots),
            total_frequency,
            metadata: None,
        };
        dictionary.mixed = collect_mixed_keys(
            &dictionary.texts,
            &dictionary.keys,
            &dictionary.index,
            &dictionary.slots,
        );
        dictionary
    }

    /// 按文件内容选加载方式：SQLite 词库（`.db`）读进内存，`.qj` 容器直接映射，否则当 TSV 解析。
    pub fn from_path(path: impl AsRef<Path>) -> Result<Self, DictionaryError> {
        let path = path.as_ref();
        if db::is_db(path) {
            db::open(path)
        } else if Container::is_qj(path) {
            Self::open_qj(path)
        } else {
            Self::parse(&std::fs::read_to_string(path)?)
        }
    }

    /// 写成 SQLite 词库（`.db`）。`metadata.entries` 由词条数决定，不用调用方填。
    pub fn write_db(&self, path: &Path, metadata: &Metadata) -> Result<(), DictionaryError> {
        let metadata = Metadata {
            entries: self.len() as u64,
            ..metadata.clone()
        };
        db::write(self, path, &metadata)
    }

    /// 打开 `.qj` 词库：映射四个分节，逐条校验偏移落在 arena 内且在字符边界上（坏文件报错而不是查询时 panic）。
    pub fn open_qj(path: &Path) -> Result<Self, DictionaryError> {
        let container = Container::open(path, Kind::Dictionary)?;
        let texts = container.text(TEXT_TAG)?;
        let keys = container.text(KEYS_TAG)?;
        let index: Table<KeyIndex> = container.table(INDEX_TAG)?;
        let slots: Table<Slot> = container.table(SLOTS_TAG)?;
        let mut total_frequency = 0u64;
        for slot in slots.iter() {
            let start = slot.text_start as usize;
            if texts
                .get(start..start + usize::from(slot.text_len))
                .is_none()
            {
                return Err(DictionaryError::Corrupt(
                    "slot points outside the text arena",
                ));
            }
            total_frequency += u64::from(slot.frequency);
        }
        for entry in index.iter() {
            let start = entry.key_start as usize;
            if keys
                .get(start..start + usize::from(entry.key_len))
                .is_none()
            {
                return Err(DictionaryError::Corrupt("key points outside the key arena"));
            }
            let first = entry.first_slot as usize;
            if first + entry.slot_count as usize > slots.len() {
                return Err(DictionaryError::Corrupt(
                    "key points outside the slot table",
                ));
            }
        }
        let has_legacy_keys = index.iter().any(|entry| {
            let start = entry.key_start as usize;
            keys[start..start + usize::from(entry.key_len)]
                .split(' ')
                .any(|syllable| canonical_syllable(syllable) != syllable)
        });
        if has_legacy_keys {
            let metadata = container.metadata().clone();
            let mut owned_keys = String::with_capacity(keys.len());
            let mut rows = Vec::with_capacity(slots.len());
            for entry in index.iter() {
                let start = entry.key_start as usize;
                let key = &keys[start..start + usize::from(entry.key_len)];
                let key_start = owned_keys.len() as u32;
                for (position, syllable) in key.split(' ').enumerate() {
                    if position > 0 {
                        owned_keys.push(' ');
                    }
                    owned_keys.push_str(canonical_syllable(syllable));
                }
                let key_len = (owned_keys.len() as u32 - key_start) as u16;
                let first = entry.first_slot as usize;
                for slot in &slots[first..first + entry.slot_count as usize] {
                    rows.push(Row {
                        key_start,
                        key_len,
                        slot: *slot,
                    });
                }
            }
            let mut dictionary = Self::assemble(texts.to_string(), owned_keys, rows);
            dictionary.metadata = Some(metadata);
            tracing::debug!(
                entries = dictionary.slots.len(),
                keys = dictionary.index.len(),
                "旧词库键已规范化"
            );
            return Ok(dictionary);
        }
        tracing::debug!(
            entries = slots.len(),
            keys = index.len(),
            name = %container.metadata().name,
            "词库已映射"
        );
        let mut dictionary = Self {
            texts,
            keys,
            index,
            mixed: Vec::new(),
            slots,
            total_frequency,
            metadata: Some(container.metadata().clone()),
        };
        dictionary.mixed = collect_mixed_keys(
            &dictionary.texts,
            &dictionary.keys,
            &dictionary.index,
            &dictionary.slots,
        );
        Ok(dictionary)
    }

    /// 写成 `.qj`：内存里的四段原样落盘（老容器，读得比 SQLite 快，暂留给对比 / 回滚）。`metadata.entries` 会填成词条数。
    pub fn write_qj(&self, path: &Path, metadata: &Metadata) -> Result<(), DictionaryError> {
        use cloudime_format::Writer;
        let metadata = Metadata {
            entries: self.slots.len() as u64,
            ..metadata.clone()
        };
        Writer::new(Kind::Dictionary, &metadata)?
            .section(TEXT_TAG, self.texts.as_bytes())
            .section(KEYS_TAG, self.keys.as_bytes())
            .section(INDEX_TAG, self.index.as_bytes())
            .section(SLOTS_TAG, self.slots.as_bytes())
            .write_to(path)?;
        Ok(())
    }

    /// `.qj` 里的来历；TSV 解析的返回 `None`。
    pub fn metadata(&self) -> Option<&Metadata> {
        self.metadata.as_ref()
    }

    pub fn len(&self) -> usize {
        self.slots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// 全部词频之和。
    pub fn total_frequency(&self) -> u64 {
        self.total_frequency
    }

    /// 全部词目，按拼音键的字节序、同一个键下按词频降序。给反查（汉字 → 读音）建索引用。
    pub fn entries(&self) -> impl Iterator<Item = Match<'_>> + '_ {
        self.index.iter().flat_map(move |entry| {
            let key = self.key(entry);
            let range =
                entry.first_slot as usize..entry.first_slot as usize + entry.slot_count as usize;
            self.slots[range].iter().map(move |slot| Match {
                text: self.text(slot),
                pinyin: key,
                frequency: slot.frequency,
                exact: true,
            })
        })
    }

    /// 中英混杂词按原始输入直接匹配：键里每个单字母逐个对齐输入字母，多字母音节按拼音比较
    /// （`j/q/x/y + u` 与 `v` 写法等价），忽略 `'`。只收正好覆盖整段输入的键。
    ///
    /// 混杂词的键按数据规范是「字母逐个 + 汉字拼音」（`feng kuang d i s s`），输入是连续字母
    /// （`fengkuangdiss`），拼音切分器会把 `d i s s` 切成 `di s s` 或切不动 `u/i/v`，所以这里单独对齐。
    pub fn lookup_mixed(&self, input: &str) -> Vec<Match<'_>> {
        let letters: String = input
            .chars()
            .filter(|character| *character != '\'')
            .map(|character| character.to_ascii_lowercase())
            .collect();
        if letters.is_empty() {
            return Vec::new();
        }
        let mut matches = Vec::new();
        for entry in &self.mixed {
            let key_start = entry.key_start as usize;
            let key_end = key_start + entry.key_len as usize;
            let key = &self.keys[key_start..key_end];
            if !mixed_key_matches(key, &letters) {
                continue;
            }
            let first = entry.first_slot as usize;
            let last = first + entry.slot_count as usize;
            for slot in &self.slots[first..last] {
                matches.push(Match {
                    text: self.text(slot),
                    pinyin: key,
                    frequency: slot.frequency,
                    exact: true,
                });
            }
        }
        matches
    }

    /// 只查音节数与模式长度**恰好相等**的词：整句转换的词图每个格子只要正好覆盖这几个音节的词，
    /// 输入前缀出候选也只要这种。与 [`Self::lookup_pattern`] 同一套收窄，只是最后一级不收更长的词、
    /// 简拼位置只看每个音节块的第一条键，代价与匹配到的音节组合数成正比。
    pub fn lookup_exact(&self, pattern: &[SyllablePattern<'_>]) -> Vec<Match<'_>> {
        let positions: Vec<&[SyllablePattern<'_>]> =
            pattern.iter().map(std::slice::from_ref).collect();
        self.lookup_positions(&positions, LookupLimit::ALL.mode(true))
    }

    /// 按音节序列查词。
    ///
    /// - 完整音节：命中音节序列相同的词，以及以该序列为前缀的更长词。
    /// - `last_is_partial` 为真时，最后一个音节按前缀匹配（如 `kai f` 命中 `kai fa`、`kai fang`）。
    pub fn lookup(&self, syllables: &[&str], last_is_partial: bool) -> Vec<Match<'_>> {
        let count = syllables.len();
        let pattern: Vec<SyllablePattern<'_>> = syllables
            .iter()
            .enumerate()
            .map(|(i, s)| SyllablePattern {
                text: s,
                complete: !(last_is_partial && i + 1 == count),
                initial: false,
                group: &[],
            })
            .collect();
        self.lookup_pattern(&pattern)
    }

    /// 按模式查词：每个位置可以是完整音节，也可以是前缀 / 声母（简拼）。
    /// 命中音节数 ≥ 模式长度、逐位满足模式的词。
    pub fn lookup_pattern(&self, pattern: &[SyllablePattern<'_>]) -> Vec<Match<'_>> {
        let positions: Vec<&[SyllablePattern<'_>]> =
            pattern.iter().map(std::slice::from_ref).collect();
        self.lookup_positions(&positions, LookupLimit::ALL.mode(false))
    }

    /// 每个位置给多种写法（模糊音：`zi` 也接受 `zhi`），命中音节数 ≥ 位置数、逐位满足其中一种写法的词。
    ///
    /// 同一位置的写法之间不能互相覆盖（前缀 `z` 已包含前缀 `zh`，两者不要同时给；同一写法不要重复），
    /// 否则命中会重复出现。调用方按这个契约生成写法，这里不去重。
    pub fn lookup_pattern_alt<'p>(
        &self,
        positions: &[impl AsRef<[SyllablePattern<'p>]>],
    ) -> Vec<Match<'_>> {
        self.lookup_positions(positions, LookupLimit::ALL.mode(false))
    }

    /// [`Self::lookup_pattern_alt`] 的限量版：每个命中键最多取 `per_key` 条（键内按词频降序）。
    ///
    /// 单字母 / 双字母输入会命中十几万个词（`z` 有 17 万），全收下来再排序会把按键预算吃光；
    /// 只取每个音节键最常用的前几条，排名前列的候选不变，代价从键数 × 键内词数降到键数 × `per_key`。
    pub fn lookup_pattern_alt_limited<'p>(
        &self,
        positions: &[impl AsRef<[SyllablePattern<'p>]>],
        per_key: usize,
    ) -> Vec<Match<'_>> {
        self.lookup_positions(
            positions,
            LookupLimit {
                per_key,
                max_syllables: usize::MAX,
            }
            .mode(false),
        )
    }

    /// 只收音节数不超过 `max_syllables` 的键（`z` 这类单字母输入只留单音节词）。
    pub fn lookup_pattern_alt_short<'p>(
        &self,
        positions: &[impl AsRef<[SyllablePattern<'p>]>],
        per_key: usize,
        max_syllables: usize,
    ) -> Vec<Match<'_>> {
        self.lookup_positions(
            positions,
            LookupLimit {
                per_key,
                max_syllables,
            }
            .mode(false),
        )
    }

    /// [`Self::lookup_exact`] 的多写法版。
    pub fn lookup_exact_alt<'p>(
        &self,
        positions: &[impl AsRef<[SyllablePattern<'p>]>],
    ) -> Vec<Match<'_>> {
        self.lookup_positions(positions, LookupLimit::ALL.mode(true))
    }

    /// [`Self::lookup_exact_alt`] 的限量版；语义同 [`Self::lookup_pattern_alt_limited`]。
    pub fn lookup_exact_alt_limited<'p>(
        &self,
        positions: &[impl AsRef<[SyllablePattern<'p>]>],
        per_key: usize,
    ) -> Vec<Match<'_>> {
        self.lookup_positions(
            positions,
            LookupLimit {
                per_key,
                max_syllables: usize::MAX,
            }
            .mode(true),
        )
    }

    /// [`Self::lookup_exact_alt`] 的短输入限量版；语义同 [`Self::lookup_pattern_alt_short`]。
    pub fn lookup_exact_alt_short<'p>(
        &self,
        positions: &[impl AsRef<[SyllablePattern<'p>]>],
        per_key: usize,
        max_syllables: usize,
    ) -> Vec<Match<'_>> {
        self.lookup_positions(
            positions,
            LookupLimit {
                per_key,
                max_syllables,
            }
            .mode(true),
        )
    }

    /// 键按字节序排好，所以「以某段前缀开头的键」总是一段连续区间：逐个音节位置用二分收窄区间，
    /// 完整音节直接定位到 `前缀 + 音节 + 空格`，简拼位置按区间里出现的不同音节跳着扫（每个音节只看一条键就能算出它的子区间）。
    /// 代价只和匹配到的音节组合数成正比，与首音节下有多少键无关；一个位置的多种写法逐个走，代价相加而不相乘。
    fn lookup_positions<'p>(
        &self,
        positions: &[impl AsRef<[SyllablePattern<'p>]>],
        mode: LookupMode,
    ) -> Vec<Match<'_>> {
        let mut matches = Vec::new();
        if positions.is_empty() || positions.iter().any(|p| p.as_ref().is_empty()) {
            return matches;
        }
        let mut prefix = String::with_capacity(positions.len() * 6);
        self.narrow(
            positions,
            0,
            &mut prefix,
            0..self.index.len(),
            mode,
            &mut matches,
        );
        matches
    }

    /// 在 `range`（其中的键都以 `prefix` 开头，`prefix` 为空或以空格结尾）里按 `positions[depth..]` 继续收窄。
    /// `exact_only` 为真时只收音节数正好等于位置数的词。
    fn narrow<'a, 'p>(
        &'a self,
        positions: &[impl AsRef<[SyllablePattern<'p>]>],
        depth: usize,
        prefix: &mut String,
        range: Range<usize>,
        mode: LookupMode,
        out: &mut Vec<Match<'a>>,
    ) {
        let last = depth + 1 == positions.len();
        let base_len = prefix.len();
        for current in positions[depth].as_ref() {
            prefix.truncate(base_len);
            prefix.push_str(canonical_syllable(current.text));
            let sub = self.prefix_range(prefix, range.clone());
            if sub.is_empty() {
                continue;
            }
            // 区间已经很小：直接逐键比对剩下的模式，比继续二分 + 递归便宜（全简拼时小块极多）。
            // 当前位置只按这一种写法比（`an` 的区间里也有 `ang…`，那些留给 `ang` 那一轮，否则重复）
            let special = current.initial || !current.group.is_empty();
            if sub.len() <= LINEAR_SCAN_LIMIT || (special && last) {
                self.scan_range(current, &positions[depth + 1..], base_len, sub, mode, out);
                continue;
            }
            match (current.complete, last) {
                // 完整且是最后一个：正好这个键的词精确命中，`键 + 空格` 开头的更长词也收
                (true, true) => {
                    if let Some(entry) = self.index[sub.clone()]
                        .first()
                        .filter(|entry| self.key(entry).len() == prefix.len())
                    {
                        self.push_matches(entry, true, mode.limit, out);
                    }
                    if !mode.exact_only {
                        prefix.push(' ');
                        for entry in &self.index[self.prefix_range(prefix, sub)] {
                            self.push_matches(entry, false, mode.limit, out);
                        }
                    }
                }
                (true, false) => {
                    prefix.push(' ');
                    let deeper = self.prefix_range(prefix, sub);
                    self.narrow(positions, depth + 1, prefix, deeper, mode, out);
                }
                // 前缀且是最后一个、全都要：区间里全是命中，音节数正好等于位置数的才精确
                (false, true) if !mode.exact_only => {
                    for entry in &self.index[sub] {
                        let exact = !self.key(entry)[base_len..].contains(' ');
                        self.push_matches(entry, exact, mode.limit, out);
                    }
                }
                // 前缀且后面还有（或只要精确的）：按区间里实际出现的音节逐块进入，
                // 每块第一条键若正好到此为止就是该音节的精确词
                _ => {
                    let mut position = sub.start;
                    while position < sub.end {
                        let key = self.key(&self.index[position]);
                        let syllable = key[base_len..].split(' ').next().unwrap_or_default();
                        prefix.truncate(base_len);
                        prefix.push_str(syllable);
                        if last {
                            if key.len() == prefix.len() {
                                self.push_matches(&self.index[position], true, mode.limit, out);
                            }
                            prefix.push(' ');
                            position = self
                                .prefix_range(prefix, position..sub.end)
                                .end
                                .max(position + 1);
                            continue;
                        }
                        prefix.push(' ');
                        // 这个音节名下的键：先是可能存在的「正好到此为止」的键，然后是 `音节 + 空格` 开头的一段
                        let block = self.prefix_range(prefix, position..sub.end);
                        if current.accepts(syllable) {
                            self.narrow(positions, depth + 1, prefix, block.clone(), mode, out);
                        }
                        position = block.end.max(position + 1);
                    }
                }
            }
        }
        prefix.truncate(base_len);
    }

    /// 逐键比对：`range` 里每个键从字节偏移 `offset` 起，第一个音节满足 `first`、后面依次满足 `rest` 之一写法的才收。
    fn scan_range<'a, 'p>(
        &'a self,
        first: &SyllablePattern<'p>,
        rest: &[impl AsRef<[SyllablePattern<'p>]>],
        offset: usize,
        range: Range<usize>,
        mode: LookupMode,
        out: &mut Vec<Match<'a>>,
    ) {
        for entry in &self.index[range] {
            let mut syllables = self.key(entry)[offset..].split(' ');
            let accepted = syllables.next().is_some_and(|s| first.accepts(s))
                && rest.iter().all(|position| {
                    syllables
                        .next()
                        .is_some_and(|s| position.as_ref().iter().any(|p| p.accepts(s)))
                });
            if accepted {
                let exact = syllables.next().is_none();
                if exact || !mode.exact_only {
                    self.push_matches(entry, exact, mode.limit, out);
                }
            }
        }
    }

    /// `range` 里以 `prefix` 开头的键所在的子区间（可能为空）。
    fn prefix_range(&self, prefix: &str, range: Range<usize>) -> Range<usize> {
        let entries = &self.index[range.clone()];
        let start = range.start + entries.partition_point(|entry| self.key(entry) < prefix);
        let end = start
            + self.index[start..range.end]
                .partition_point(|entry| self.key(entry).starts_with(prefix));
        start..end
    }

    fn key(&self, entry: &KeyIndex) -> &str {
        &self.keys[entry.key_start as usize..entry.key_start as usize + entry.key_len as usize]
    }

    /// 键里的音节数（`z` 是 1，`zhong guo` 是 2）。
    fn syllable_count(key: &str) -> usize {
        if key.contains(' ') {
            key.split(' ').count()
        } else {
            1
        }
    }

    fn text(&self, slot: &Slot) -> &str {
        &self.texts[slot.text_start as usize..slot.text_start as usize + slot.text_len as usize]
    }

    /// 把一个键下的词目追加为命中；每键最多 `limit.per_key` 条（键内按词频降序），
    /// 键的音节数超过 `limit.max_syllables` 时整键跳过。
    fn push_matches<'a>(
        &'a self,
        entry: &KeyIndex,
        exact: bool,
        limit: LookupLimit,
        out: &mut Vec<Match<'a>>,
    ) {
        let key = self.key(entry);
        if limit.max_syllables != usize::MAX && Self::syllable_count(key) > limit.max_syllables {
            return;
        }
        let range =
            entry.first_slot as usize..entry.first_slot as usize + entry.slot_count as usize;
        for slot in self.slots[range].iter().take(limit.per_key) {
            out.push(Match {
                text: self.text(slot),
                pinyin: key,
                frequency: slot.frequency,
                exact,
            });
        }
    }

    /// 线性扫描版，只做测试基准：与 [`Self::lookup_pattern_alt`] 结果必须一致。
    #[cfg(test)]
    fn lookup_scan<'p>(&self, positions: &[Vec<SyllablePattern<'p>>]) -> Vec<Match<'_>> {
        let mut matches = Vec::new();
        for entry in self.index.iter() {
            let mut syllables = self.key(entry).split(' ');
            let accepted = positions.iter().all(|position| {
                syllables
                    .next()
                    .is_some_and(|s| position.iter().any(|p| p.accepts(s)))
            });
            if accepted {
                let exact = syllables.next().is_none();
                self.push_matches(entry, exact, LookupLimit::ALL, &mut matches);
            }
        }
        matches
    }
}

/// 找出中英混杂词（文本同时含汉字与拉丁字母）的键；只有这些键需要按原始字母直接匹配。
fn collect_mixed_keys(
    texts: &Text,
    keys: &Text,
    index: &Table<KeyIndex>,
    slots: &Table<Slot>,
) -> Vec<KeyIndex> {
    index
        .iter()
        .copied()
        .filter(|entry| {
            let start = entry.key_start as usize;
            let end = start + entry.key_len as usize;
            let key = &keys[start..end];
            if !key.split(' ').any(|token| token.len() == 1) {
                return false;
            }
            let first = entry.first_slot as usize;
            let last = first + entry.slot_count as usize;
            slots[first..last].iter().any(|slot| {
                let start = slot.text_start as usize;
                let end = start + slot.text_len as usize;
                db::is_mixed(&texts[start..end])
            })
        })
        .collect()
}

/// 输入的连续字母是否正好对齐 `key` 的各个词：单字母键逐个对字母，其余按拼音音节比较。
fn mixed_key_matches(key: &str, input: &str) -> bool {
    let mut rest = input;
    for token in key.split(' ') {
        let length = token.len();
        let Some(chunk) = rest.get(..length) else {
            return false;
        };
        if length == 1 {
            if chunk != token {
                return false;
            }
        } else if canonical_syllable(chunk) != token {
            return false;
        }
        rest = &rest[length..];
    }
    rest.is_empty()
}

#[cfg(test)]
mod tests;
