//! 形码提示表：文字 → 它的其它编码（缩减码、声声词、数选码）。
//!
//! 声笔方案在候选右侧提示同一个字词的另一种打法：敲全码时提示简码、敲常规码时提示声声词。
//! 数据由 `dict-convert` 从词典的 `code` 与 `stem` 列聚合，格式 `文字<TAB>码1 码2 …`。

use std::collections::HashMap;

/// 一张提示表。
#[derive(Debug, Default)]
pub struct HintTable {
    entries: HashMap<Box<str>, Box<[Box<str>]>>,
}

impl HintTable {
    /// 解析 `文字<TAB>码1 码2 …`；文字为空、没有码的行跳过，原因收在第二个值里。
    pub fn parse(source: &str) -> (Self, Vec<String>) {
        let mut entries: HashMap<Box<str>, Vec<Box<str>>> = HashMap::new();
        let mut problems = Vec::new();
        for (index, raw) in source.lines().enumerate() {
            let line = raw.trim().trim_start_matches('\u{feff}');
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut fields = line.split('\t');
            let Some(text) = fields.next().map(str::trim).filter(|text| !text.is_empty()) else {
                problems.push(format!("第 {} 行：没有文字，已跳过", index + 1));
                continue;
            };
            let codes: Vec<Box<str>> = fields
                .next()
                .map(|list| {
                    list.split_whitespace()
                        .filter(|code| !code.is_empty())
                        .map(Box::from)
                        .collect()
                })
                .unwrap_or_default();
            if codes.is_empty() {
                problems.push(format!("第 {} 行：没有编码，已跳过", index + 1));
                continue;
            }
            entries.entry(Box::from(text)).or_default().extend(codes);
        }
        let entries = entries
            .into_iter()
            .map(|(text, mut codes)| {
                codes.sort_unstable();
                codes.dedup();
                (text, codes.into_boxed_slice())
            })
            .collect();
        (Self { entries }, problems)
    }

    /// `text` 的所有提示码；没有就是空切片。
    pub fn codes(&self, text: &str) -> &[Box<str>] {
        self.entries.get(text).map_or(&[], |codes| codes)
    }

    /// 有提示码的文字数。
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_codes_and_merges_duplicates() {
        let (table, problems) =
            HintTable::parse("# 注释\n学\txx xxoo\n防\tfaio\n学\txx xxee\n只有文字\n");
        assert_eq!(problems.len(), 1);
        assert_eq!(
            table
                .codes("学")
                .iter()
                .map(|code| code.as_ref())
                .collect::<Vec<_>>(),
            ["xx", "xxee", "xxoo"]
        );
        assert_eq!(
            table
                .codes("防")
                .iter()
                .map(|code| code.as_ref())
                .collect::<Vec<_>>(),
            ["faio"]
        );
        assert!(table.codes("没有").is_empty());
    }
}
