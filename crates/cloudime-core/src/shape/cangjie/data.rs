use std::collections::HashMap;

use crate::shape::Entry;

/// 仓颉方案的附加索引：单字的全部编码下标与包围结构尾锚表。
#[derive(Debug, Default)]
pub(crate) struct CangjieData {
    /// 单字 → `Table::entries` 下标（保留全部地区字形码）。
    pub(super) codes: HashMap<char, Vec<u32>>,

    /// 单字 → 尾锚码（带 `'` 分隔的造词码）。
    pub(super) stems: HashMap<char, Box<str>>,
}

impl CangjieData {
    pub(crate) fn from_entries(entries: &[Entry]) -> Self {
        let mut codes: HashMap<char, Vec<u32>> = HashMap::new();
        for (index, entry) in entries.iter().enumerate() {
            let mut chars = entry.text.chars();
            let Some(ch) = chars.next() else {
                continue;
            };
            if chars.next().is_some() {
                continue;
            }
            if let Ok(index) = u32::try_from(index) {
                codes.entry(ch).or_default().push(index);
            }
        }
        Self {
            codes,
            stems: HashMap::new(),
        }
    }
}
