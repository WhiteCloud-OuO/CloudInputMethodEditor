//! 知意 `tokenizer.json` 的分词（BPE + 字节兜底），只做编码。
//!
//! 照 `tokenizers` 对这份配置的行为：先按附加词（`added_tokens`，取最左最长，`lstrip` 吞掉左边的空白）切开，
//! 其余各段空格换成 `▁`、段首不是 `▁` 就补一个、在每个 `▁` 前断开，逐段从单字起按合并表的名次合并；
//! 词表里没有的字拆成 `<0xXX>` 字节。不用 `tokenizers`：它给 25.6 万词、58 万条合并规则建的通用结构常驻与加载峰值都大得多
//! （数字见 crate-notes），这里用紧凑的字符串 arena + 哈希槽保存词表、排序数组保存合并规则，
//! 反序列化时直接流式建表，不再先落一份大的中间 `HashMap` / `Vec<(Cow, Cow)>`；输入文件 mmap 只读解析。

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;
use std::path::Path;

use cloudime_format::hash;
use serde::Deserialize;
use serde::Deserializer;
use serde::de::Error as _;
use serde::de::{DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor};

use crate::NeuralError;

const SPACE: char = '▁';

pub(super) struct Bpe {
    /// 词表：字符串 arena + 定长条目 + 开放寻址哈希槽（槽里是条目下标）。
    vocab: VocabTable,

    /// 相邻两个 token 的合并规则，按 `key = (left << 32) | right` 排序；名次小的先合并。
    merges: Vec<MergeRule>,

    /// 附加词按首字分组，同组长的在前。
    added: HashMap<char, Vec<AddedToken>>,

    unk: Option<u32>,
}

struct AddedToken {
    content: Box<str>,

    id: u32,

    lstrip: bool,
}

#[derive(Clone, Copy)]
struct VocabEntry {
    start: u32,
    len: u32,
    token: u32,
}

#[derive(Default)]
struct VocabTable {
    texts: String,
    entries: Vec<VocabEntry>,
    slots: Vec<u32>,
}

impl VocabTable {
    fn push(&mut self, text: &str, token: u32) -> Result<(), &'static str> {
        let start = u32::try_from(self.texts.len()).map_err(|_| "tokenizer vocab too large")?;
        let len = u32::try_from(text.len()).map_err(|_| "tokenizer piece too long")?;
        self.texts.push_str(text);
        self.entries.push(VocabEntry { start, len, token });
        Ok(())
    }

    fn finish(&mut self) {
        self.slots = hash::build(self.entries.len(), |index| self.text(index));
    }

    fn text(&self, index: u32) -> &str {
        let entry = self.entries[index as usize];
        let start = entry.start as usize;
        &self.texts[start..start + entry.len as usize]
    }

    fn get(&self, text: &str) -> Option<u32> {
        let index = hash::find(&self.slots, text, |index| self.text(index))?;
        self.entries.get(index as usize).map(|entry| entry.token)
    }
}

#[derive(Clone, Copy)]
struct MergeRule {
    key: u64,
    rank: u32,
    merged: u32,
}

#[derive(Deserialize)]
struct File<'a> {
    #[serde(borrow)]
    added_tokens: Vec<FileAddedToken<'a>>,

    model: ModelJson,
}

#[derive(Deserialize)]
struct FileAddedToken<'a> {
    id: u32,

    #[serde(borrow)]
    content: Piece<'a>,

    #[serde(default)]
    lstrip: bool,
}

/// 没有转义的字符串直接借文件里的，省下百万次小分配。
#[derive(Deserialize, PartialEq, Eq, Hash)]
struct Piece<'a>(#[serde(borrow)] Cow<'a, str>);

struct ModelJson {
    vocab: VocabTable,
    merges: Vec<MergeRule>,
    unk: Option<u32>,
}

impl<'de> Deserialize<'de> for ModelJson {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_map(ModelVisitor)
    }
}

struct ModelVisitor;

impl<'de> Visitor<'de> for ModelVisitor {
    type Value = ModelJson;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("tokenizer model")
    }

    fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
    where
        A: MapAccess<'de>,
    {
        let mut vocab = VocabTable::default();
        let mut merges: Vec<MergeRule> = Vec::new();
        let mut unk_token: Option<Piece<'de>> = None;
        let mut has_vocab = false;
        while let Some(key) = map.next_key::<String>()? {
            match key.as_str() {
                "vocab" => {
                    map.next_value_seed(VocabSeed { vocab: &mut vocab })?;
                    vocab.finish();
                    has_vocab = true;
                }
                "merges" => {
                    if !has_vocab {
                        return Err(A::Error::custom("tokenizer.json merges before vocab"));
                    }
                    map.next_value_seed(MergesSeed {
                        vocab: &vocab,
                        merges: &mut merges,
                    })?;
                }
                "unk_token" => {
                    unk_token = map.next_value::<Option<Piece<'de>>>()?;
                }
                _ => {
                    let _: IgnoredAny = map.next_value()?;
                }
            }
        }
        let unk = unk_token.and_then(|token| vocab.get(token.0.as_ref()));
        Ok(ModelJson { vocab, merges, unk })
    }
}

struct VocabSeed<'a> {
    vocab: &'a mut VocabTable,
}

impl<'de> DeserializeSeed<'de> for VocabSeed<'_> {
    type Value = ();

    fn deserialize<D>(self, deserializer: D) -> Result<(), D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_map(VocabVisitor { vocab: self.vocab })
    }
}

struct VocabVisitor<'a> {
    vocab: &'a mut VocabTable,
}

impl<'de> Visitor<'de> for VocabVisitor<'_> {
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("tokenizer vocab map")
    }

    fn visit_map<A>(self, mut map: A) -> Result<(), A::Error>
    where
        A: MapAccess<'de>,
    {
        while let Some(piece) = map.next_key::<Piece<'de>>()? {
            let token: u32 = map.next_value()?;
            self.vocab
                .push(piece.0.as_ref(), token)
                .map_err(A::Error::custom)?;
        }
        Ok(())
    }
}

struct MergesSeed<'a> {
    vocab: &'a VocabTable,
    merges: &'a mut Vec<MergeRule>,
}

impl<'de> DeserializeSeed<'de> for MergesSeed<'_> {
    type Value = ();

    fn deserialize<D>(self, deserializer: D) -> Result<(), D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_seq(MergesVisitor {
            vocab: self.vocab,
            merges: self.merges,
        })
    }
}

struct MergesVisitor<'a> {
    vocab: &'a VocabTable,
    merges: &'a mut Vec<MergeRule>,
}

impl<'de> Visitor<'de> for MergesVisitor<'_> {
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("tokenizer merges sequence")
    }

    fn visit_seq<A>(self, mut seq: A) -> Result<(), A::Error>
    where
        A: SeqAccess<'de>,
    {
        let mut buffer = String::new();
        let mut rank: u32 = 0;
        while let Some((left, right)) = seq.next_element::<(Piece<'de>, Piece<'de>)>()? {
            let Some(left_id) = self.vocab.get(left.0.as_ref()) else {
                return Err(A::Error::custom("tokenizer.json merge outside vocab"));
            };
            let Some(right_id) = self.vocab.get(right.0.as_ref()) else {
                return Err(A::Error::custom("tokenizer.json merge outside vocab"));
            };
            buffer.clear();
            buffer.push_str(left.0.as_ref());
            buffer.push_str(right.0.as_ref());
            let Some(merged) = self.vocab.get(&buffer) else {
                return Err(A::Error::custom("tokenizer.json merge outside vocab"));
            };
            let key = (u64::from(left_id) << 32) | u64::from(right_id);
            self.merges.push(MergeRule { key, rank, merged });
            rank = rank
                .checked_add(1)
                .ok_or_else(|| A::Error::custom("tokenizer.json has too many merges"))?;
        }
        Ok(())
    }
}

impl Bpe {
    pub fn load(path: &Path) -> Result<Self, NeuralError> {
        // 映射读：32 MB 的 tokenizer.json 不先整份拷进堆，解析完映射直接解除，只剩紧凑的词表与合并表。
        let file = std::fs::File::open(path).map_err(|source| NeuralError::Io {
            path: path.to_owned(),
            source,
        })?;
        let map = unsafe { memmap2::Mmap::map(&file) }.map_err(|source| NeuralError::Io {
            path: path.to_owned(),
            source,
        })?;
        let text = std::str::from_utf8(&map)
            .map_err(|_| NeuralError::Corrupt("tokenizer.json is not UTF-8"))?;
        let File {
            added_tokens,
            model,
        } = serde_json::from_str(text).map_err(|source| NeuralError::Json {
            path: path.to_owned(),
            source,
        })?;
        let ModelJson {
            vocab,
            mut merges,
            unk,
        } = model;
        // 重复的规则后一条为准（与 `tokenizers` 建表一致）：同 key 时把名次大的排前面，dedup 保留第一条。
        merges.sort_unstable_by(|left, right| {
            left.key
                .cmp(&right.key)
                .then_with(|| right.rank.cmp(&left.rank))
        });
        merges.dedup_by_key(|rule| rule.key);
        let mut added: HashMap<char, Vec<AddedToken>> = HashMap::new();
        for token in added_tokens {
            let Some(first) = token.content.0.chars().next() else {
                continue;
            };
            added.entry(first).or_default().push(AddedToken {
                content: Box::from(token.content.0.as_ref()),
                id: token.id,
                lstrip: token.lstrip,
            });
        }
        for group in added.values_mut() {
            group.sort_by_key(|token| std::cmp::Reverse(token.content.len()));
        }
        Ok(Self {
            vocab,
            merges,
            added,
            unk,
        })
    }

    pub fn encode(&self, text: &str) -> Vec<u32> {
        let mut ids = Vec::new();
        let mut rest = 0;
        while let Some((start, end, id)) = self.next_added(text, rest) {
            self.encode_segment(&text[rest..start], &mut ids);
            ids.push(id);
            rest = end;
        }
        self.encode_segment(&text[rest..], &mut ids);
        ids
    }

    /// `from` 起第一个附加词：(含 `lstrip` 吞掉的空白在内的起点, 终点, token)。
    fn next_added(&self, text: &str, from: usize) -> Option<(usize, usize, u32)> {
        for (offset, c) in text[from..].char_indices() {
            let at = from + offset;
            let Some(token) = self
                .added
                .get(&c)
                .and_then(|group| group.iter().find(|t| text[at..].starts_with(&*t.content)))
            else {
                continue;
            };
            let start = if token.lstrip {
                text[from..at]
                    .char_indices()
                    .rev()
                    .take_while(|(_, c)| c.is_whitespace())
                    .last()
                    .map_or(at, |(i, _)| from + i)
            } else {
                at
            };
            return Some((start, at + token.content.len(), token.id));
        }
        None
    }

    fn encode_segment(&self, segment: &str, ids: &mut Vec<u32>) {
        if segment.is_empty() {
            return;
        }
        let mut normalized = segment.replace(' ', "▁");
        if !normalized.starts_with(SPACE) {
            normalized.insert(0, SPACE);
        }
        let mut word_start = 0;
        for (i, c) in normalized.char_indices() {
            if c == SPACE && i > word_start {
                self.encode_word(&normalized[word_start..i], ids);
                word_start = i;
            }
        }
        self.encode_word(&normalized[word_start..], ids);
    }

    fn encode_word(&self, word: &str, ids: &mut Vec<u32>) {
        let mut symbols: Vec<u32> = Vec::with_capacity(word.len());
        let mut buffer = [0u8; 4];
        for c in word.chars() {
            if let Some(id) = self.vocab.get(c.encode_utf8(&mut buffer)) {
                symbols.push(id);
                continue;
            }
            let bytes: Option<Vec<u32>> = c
                .encode_utf8(&mut buffer)
                .bytes()
                .map(|b| self.vocab.get(format!("<0x{b:02X}>").as_str()))
                .collect();
            match bytes {
                Some(bytes) => symbols.extend(bytes),
                None => {
                    if let Some(unk) = self.unk
                        && symbols.last() != Some(&unk)
                    {
                        symbols.push(unk);
                    }
                }
            }
        }
        while symbols.len() > 1 {
            let best = symbols
                .windows(2)
                .enumerate()
                .filter_map(|(i, pair)| {
                    let rule = self.merge(pair[0], pair[1])?;
                    Some((rule.rank, i, rule.merged))
                })
                .min_by_key(|&(rank, i, _)| (rank, i));
            let Some((_, i, merged)) = best else {
                break;
            };
            symbols[i] = merged;
            symbols.remove(i + 1);
        }
        ids.extend(symbols);
    }

    fn merge(&self, left: u32, right: u32) -> Option<MergeRule> {
        let key = (u64::from(left) << 32) | u64::from(right);
        self.merges
            .binary_search_by_key(&key, |rule| rule.key)
            .ok()
            .map(|index| self.merges[index])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_vocab_merges_and_added_tokens_encode() {
        let dir = std::env::temp_dir().join(format!("cloudime-bpe-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tokenizer.json");
        std::fs::write(
            &path,
            r#"{
                "added_tokens": [{"id": 6, "content": "<x>", "lstrip": false}],
                "model": {
                    "type": "BPE",
                    "unk_token": "<unk>",
                    "vocab": {"<unk>": 0, "a": 1, "b": 2, "▁": 3, "▁a": 4, "▁ab": 5, "<x>": 6},
                    "merges": [["▁", "a"], ["▁a", "b"]]
                }
            }"#,
        )
        .unwrap();
        let bpe = Bpe::load(&path).unwrap();
        assert_eq!(bpe.vocab.get("▁a"), Some(4));
        assert_eq!(bpe.vocab.get("missing"), None);
        assert_eq!(bpe.encode("ab"), [5]);
        assert_eq!(bpe.encode("<x>a"), [6, 4]);
        assert_eq!(bpe.unk, Some(0));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
