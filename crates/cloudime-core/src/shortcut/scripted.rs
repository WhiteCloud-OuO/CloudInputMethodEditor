//! 脚本注册的 V 模式候选：脚本层收集的纯数据，在 `Engine` 里按前缀精确查找。
//!
//! 查询期**不执行 Lua**：注册表在装配时拍一份快照，之后只读。前缀只认完全相等
//! （`vunit` 命中 `unit`，`vunitx` 不命中），避免脚本候选在声笔 / 五笔的编码里做前缀联想。

use std::collections::{BTreeMap, HashSet};

/// 一个脚本 V 模式前缀及其候选。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptVMode {
    /// `v` 之后要敲的前缀。
    pub prefix: String,

    /// 候选；查询时按 `priority` 降序、同优先级保持登记顺序。
    pub candidates: Vec<ScriptVModeCandidate>,
}

/// 脚本 V 模式的一条候选。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptVModeCandidate {
    /// 上屏文本。
    pub text: String,

    /// 候选窗显示内容；`None` 时显示 `text`。
    pub display: Option<String>,

    /// 只在脚本候选之间排序；越大越靠前。
    pub priority: i64,
}

/// 一个运行时注册的全部脚本 V 模式条目，按前缀精确查找。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ScriptVModeSet {
    entries: BTreeMap<String, Vec<ScriptVModeCandidate>>,
}

impl ScriptVModeSet {
    /// 建表：同一前缀只留第一条，候选按 `priority` 降序排、同文本只留第一条。
    pub fn new(entries: Vec<ScriptVMode>) -> Self {
        let mut set = BTreeMap::new();
        for entry in entries {
            if entry.prefix.is_empty() || set.contains_key(&entry.prefix) {
                continue;
            }
            let mut candidates = entry.candidates;
            // 稳定排序：同 priority 保持脚本给的数组顺序
            candidates.sort_by_key(|candidate| std::cmp::Reverse(candidate.priority));
            let mut seen = HashSet::new();
            candidates.retain(|candidate| seen.insert(candidate.text.clone()));
            if !candidates.is_empty() {
                set.insert(entry.prefix, candidates);
            }
        }
        Self { entries: set }
    }

    /// `prefix` 完全相等的候选；没有就是 `None`。
    pub fn candidates(&self, prefix: &str) -> Option<&[ScriptVModeCandidate]> {
        self.entries.get(prefix).map(Vec::as_slice)
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(text: &str, priority: i64) -> ScriptVModeCandidate {
        ScriptVModeCandidate {
            text: text.to_owned(),
            display: None,
            priority,
        }
    }

    #[test]
    fn candidates_are_sorted_by_priority_and_deduplicated() {
        let set = ScriptVModeSet::new(vec![ScriptVMode {
            prefix: "unit".to_owned(),
            candidates: vec![
                candidate("米", 0),
                candidate("千米", 10),
                candidate("米", 5),
                candidate("厘米", 5),
            ],
        }]);
        let texts: Vec<&str> = set
            .candidates("unit")
            .unwrap()
            .iter()
            .map(|candidate| candidate.text.as_str())
            .collect();
        assert_eq!(texts, ["千米", "米", "厘米"]);
    }

    #[test]
    fn lookup_is_exact_and_first_prefix_wins() {
        let set = ScriptVModeSet::new(vec![
            ScriptVMode {
                prefix: "unit".to_owned(),
                candidates: vec![candidate("米", 0)],
            },
            ScriptVMode {
                prefix: "unit".to_owned(),
                candidates: vec![candidate("千米", 10)],
            },
        ]);
        assert_eq!(set.len(), 1);
        assert_eq!(set.candidates("unit").unwrap()[0].text, "米");
        assert!(set.candidates("unitx").is_none());
        assert!(set.candidates("uni").is_none());
        assert!(set.candidates("").is_none());
    }
}
