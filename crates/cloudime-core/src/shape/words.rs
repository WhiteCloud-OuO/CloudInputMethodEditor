//! 形码用户词：`编码<TAB>文字<TAB>权重`，按编码前缀查。声笔 / 五笔共用。
//!
//! 用户在形码里选过多字词后，把它记在对应编码下；以后敲这个编码（或它的前缀）时，
//! 用户词排在码表候选之前。单字不记。

use std::collections::BTreeMap;

/// 一条形码用户词。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShapeWord {
    pub text: String,
    pub weight: u32,
}

/// 重复选同一个用户词时每次加的权重。
pub const LEARN_STEP: u32 = 100;

/// 编码 → 用户词列表。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ShapeWordList {
    entries: BTreeMap<String, Vec<ShapeWord>>,
}

impl ShapeWordList {
    /// 解析 `编码<TAB>文字<TAB>权重`；编码 / 文字为空、权重不是整数的行跳过。
    pub fn parse(source: &str) -> (Self, Vec<String>) {
        let mut list = Self::default();
        let mut problems = Vec::new();
        for (index, raw) in source.lines().enumerate() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut fields = line.split('\t');
            let Some(code) = fields.next().map(str::trim).filter(|code| !code.is_empty()) else {
                problems.push(format!("第 {} 行：没有编码，已跳过", index + 1));
                continue;
            };
            let Some(text) = fields.next().map(str::trim).filter(|text| !text.is_empty()) else {
                problems.push(format!("第 {} 行：没有文字，已跳过", index + 1));
                continue;
            };
            let weight = fields
                .next()
                .map(str::trim)
                .and_then(|value| value.parse::<u32>().ok())
                .unwrap_or(1000);
            list.insert(code, text, weight);
        }
        (list, problems)
    }

    /// 记一条用户词；同一 `(编码, 文字)` 取较大权重。
    pub fn insert(&mut self, code: &str, text: &str, weight: u32) {
        if code.is_empty() || text.is_empty() {
            return;
        }
        let words = self.entries.entry(code.to_owned()).or_default();
        if let Some(existing) = words.iter_mut().find(|word| word.text == text) {
            existing.weight = existing.weight.max(weight);
            return;
        }
        words.push(ShapeWord {
            text: text.to_owned(),
            weight,
        });
        words.sort_by(|left, right| {
            right
                .weight
                .cmp(&left.weight)
                .then_with(|| left.text.cmp(&right.text))
        });
    }

    /// 学一条用户词：新的用 `base_weight`，已有的每次再加 [`LEARN_STEP`]——重复选同一个词，它越来越靠前。
    pub fn learn(&mut self, code: &str, text: &str, base_weight: u32) {
        if code.is_empty() || text.is_empty() {
            return;
        }
        let weight = self
            .weight_of(code, text)
            .map_or(base_weight, |weight| weight.saturating_add(LEARN_STEP));
        self.insert(code, text, weight);
    }

    /// `(编码, 文字)` 现在的权重；没有返回 `None`。
    pub fn weight_of(&self, code: &str, text: &str) -> Option<u32> {
        self.entries
            .get(code)?
            .iter()
            .find(|word| word.text == text)
            .map(|word| word.weight)
    }

    /// 删掉某个文字的全部用户词（所有编码下），返回是否删到了。
    pub fn remove(&mut self, text: &str) -> bool {
        let mut removed = false;
        self.entries.retain(|_, words| {
            let before = words.len();
            words.retain(|word| word.text != text);
            removed |= words.len() != before;
            !words.is_empty()
        });
        removed
    }

    /// 编码以 `prefix` 开头的用户词，按编码、权重降序返回。
    pub fn candidates(&self, prefix: &str) -> Vec<(&str, &str, u32)> {
        if prefix.is_empty() {
            return Vec::new();
        }
        let mut hits = Vec::new();
        for (code, words) in self.entries.range(prefix.to_owned()..) {
            if !code.starts_with(prefix) {
                break;
            }
            for word in words {
                hits.push((code.as_str(), word.text.as_str(), word.weight));
            }
        }
        hits
    }

    /// 落盘用的条目：编码、文字、权重。
    pub fn entries(&self) -> impl Iterator<Item = (&str, &str, u32)> {
        self.entries.iter().flat_map(|(code, words)| {
            words
                .iter()
                .map(move |word| (code.as_str(), word.text.as_str(), word.weight))
        })
    }

    pub fn len(&self) -> usize {
        self.entries.values().map(Vec::len).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_prefix_lookup_and_updates_weights() {
        let (mut list, problems) =
            ShapeWordList::parse("b'a\t边缘\t1000\nb'a\t边缘\t1200\nb,aa\t班级\t800\n");
        assert!(problems.is_empty());
        assert_eq!(list.len(), 2);
        assert_eq!(list.candidates("b'"), [("b'a", "边缘", 1200)]);
        assert_eq!(list.candidates("b'").len(), 1);
        assert_eq!(list.candidates("b,")[0], ("b,aa", "班级", 800));
        list.insert("b'a", "边缘", 1500);
        assert_eq!(list.candidates("b'a")[0].2, 1500);
    }
}
