//! 声笔反查用的小表：`文字<TAB>声笔码<TAB>部首`。
//!
//! 只存单字 / 词的码与部首，按文字精确查找；查询 `a` 拼音反查时给候选加注。

use std::collections::HashMap;

/// 一个文字的反查信息。
#[derive(Debug, Clone)]
pub struct ReverseEntry {
    /// 声笔码（`sbfc` 4 码）。
    pub code: Box<str>,

    /// 部首；没有就是空。
    pub radical: Option<Box<str>>,
}

/// 文字 → 反查信息。
#[derive(Debug, Default)]
pub struct ReverseTable {
    by_text: HashMap<Box<str>, ReverseEntry>,
}

impl ReverseTable {
    /// 解析 `文字<TAB>码<TAB>部首`；坏行跳过并返回原因。
    pub fn parse(source: &str) -> (Self, Vec<String>) {
        let mut by_text: HashMap<Box<str>, ReverseEntry> = HashMap::new();
        let mut problems = Vec::new();
        for (index, raw) in source.lines().enumerate() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut fields = line.split('\t');
            let Some(text) = fields.next().map(str::trim).filter(|text| !text.is_empty()) else {
                problems.push(format!("第 {} 行：没有文字，已跳过", index + 1));
                continue;
            };
            let Some(code) = fields.next().map(str::trim).filter(|code| !code.is_empty()) else {
                problems.push(format!("第 {} 行：没有码，已跳过", index + 1));
                continue;
            };
            let radical = fields
                .next()
                .map(str::trim)
                .filter(|radical| !radical.is_empty())
                .map(|radical| radical.into());
            by_text.insert(
                text.into(),
                ReverseEntry {
                    code: code.into(),
                    radical,
                },
            );
        }
        (Self { by_text }, problems)
    }

    pub fn get(&self, text: &str) -> Option<&ReverseEntry> {
        self.by_text.get(text)
    }

    pub fn len(&self) -> usize {
        self.by_text.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_text.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_code_and_radical() {
        let (table, problems) = ReverseTable::parse("防\tfaio\t阝\n房\tfoae\t户\n");
        assert!(problems.is_empty());
        assert_eq!(table.get("防").unwrap().code.as_ref(), "faio");
        assert_eq!(table.get("防").unwrap().radical.as_deref(), Some("阝"));
        assert!(table.get("无").is_none());
    }
}
