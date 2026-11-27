//! 飞单大写词用的 4 码前缀表：`code4<TAB>文字<TAB>权重`，按 code4 排好，运行时建范围索引。
//!
//! 表来自 `sbfm.extended.dict.yaml` 的前 4 码，106 万条左右。文字放在一个字符串 arena 里，
//! 每行只存偏移 / 长度 / 权重，避免为每条词单独分配 `String`。

use std::collections::HashMap;
use std::ops::Range;

/// 一行：文字在 `texts` 里的字节范围 + 权重。
#[derive(Debug, Clone, Copy)]
struct Row {
    start: u32,
    len: u16,
    weight: u16,
}

/// 4 码前缀表。
#[derive(Debug, Default)]
pub struct ExtendedTable {
    rows: Vec<Row>,
    texts: String,
    by_code: HashMap<u32, Range<u32>>,
}

impl ExtendedTable {
    /// 解析按 `code4` 排好序的 `code4<TAB>文字<TAB>权重`；坏行跳过，原因收在第二个返回值里。
    ///
    /// 文件必须按 code4 升序（`dict-convert shengbi-extended` 会保证）；不排序的输入会得到错误范围。
    pub fn parse(source: &str) -> (Self, Vec<String>) {
        let mut rows: Vec<Row> = Vec::new();
        let mut texts = String::new();
        let mut by_code: HashMap<u32, Range<u32>> = HashMap::new();
        let mut problems = Vec::new();
        let mut last_code: Option<u32> = None;
        let mut range_start = 0u32;
        for (index, raw) in source.lines().enumerate() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut fields = line.split('\t');
            let Some(code) = fields.next().map(str::trim) else {
                continue;
            };
            let Some(text) = fields.next().map(str::trim).filter(|text| !text.is_empty()) else {
                problems.push(format!("第 {} 行：没有文字，已跳过", index + 1));
                continue;
            };
            let Some(key) = code_key(code) else {
                problems.push(format!(
                    "第 {} 行：code4 `{code}` 不合法，已跳过",
                    index + 1
                ));
                continue;
            };
            let weight = fields
                .next()
                .map(str::trim)
                .and_then(|value| value.parse::<u16>().ok())
                .unwrap_or(0);
            if last_code != Some(key) {
                if let Some(previous) = last_code {
                    by_code.insert(previous, range_start..rows.len() as u32);
                }
                last_code = Some(key);
                range_start = rows.len() as u32;
            }
            let start = texts.len() as u32;
            texts.push_str(text);
            rows.push(Row {
                start,
                len: text.len() as u16,
                weight,
            });
        }
        if let Some(previous) = last_code {
            by_code.insert(previous, range_start..rows.len() as u32);
        }
        (
            Self {
                rows,
                texts,
                by_code,
            },
            problems,
        )
    }

    /// `code4` 下文字长度在 `min_chars..=max_chars`（`max_chars = None` 表示不限）的候选，
    /// 按权重降序、文字升序，最多 `limit` 条。
    pub fn candidates(
        &self,
        code: &str,
        min_chars: usize,
        max_chars: Option<usize>,
        limit: usize,
    ) -> Vec<(&str, u16)> {
        if limit == 0 {
            return Vec::new();
        }
        let Some(key) = code_key(code) else {
            return Vec::new();
        };
        let Some(range) = self.by_code.get(&key) else {
            return Vec::new();
        };
        let mut hits: Vec<(&str, u16)> = range
            .clone()
            .filter_map(|index| {
                let row = self.rows.get(index as usize)?;
                let text = self
                    .texts
                    .get(row.start as usize..(row.start as usize + row.len as usize))?;
                let chars = text.chars().count();
                (chars >= min_chars && max_chars.is_none_or(|max| chars <= max))
                    .then_some((text, row.weight))
            })
            .collect();
        hits.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(right.0)));
        hits.truncate(limit);
        hits
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}

/// 4 个小写字母 → `0..26^4` 的整数。
fn code_key(code: &str) -> Option<u32> {
    if code.len() != 4 || !code.bytes().all(|byte| byte.is_ascii_lowercase()) {
        return None;
    }
    let mut key = 0u32;
    for byte in code.bytes() {
        key = key * 26 + u32::from(byte - b'a');
    }
    Some(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indexes_code_prefixes_and_filters_by_word_length() {
        let source = "\
bjjc\t编辑\t30
bjms\t编码\t11
jsjm\t计算机\t44
jsjm\t计算\t20
jsjm\t计算所\t3
";
        let (table, problems) = ExtendedTable::parse(source);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(table.candidates("jsjm", 4, None, 10).is_empty());
        assert_eq!(
            table.candidates("jsjm", 2, Some(3), 10),
            [("计算机", 44), ("计算", 20), ("计算所", 3)]
        );
        assert_eq!(table.candidates("jsjm", 1, None, 1), [("计算机", 44)]);
        assert!(table.candidates("zzzz", 1, None, 10).is_empty());
        assert!(table.candidates("jsj", 1, None, 10).is_empty());
    }
}
