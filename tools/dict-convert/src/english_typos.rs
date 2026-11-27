//! 英文误拼表：`06_misspellings.tsv` + `english.tsv` → `data/generated/english-typos.tsv`。
//!
//! 只保留纯字母、非自映射、建议词确实在英文词表里的行；一个误拼最多留 5 条建议，
//! 全小写输出并按「误拼 → 建议词」排序，生成结果可重复。

use std::collections::{HashMap, HashSet};
use std::path::Path;

use cloudime_dictionary::WordList;
use tracing::info;

use crate::error::ConvertError;

/// 一个误拼最多留几条建议。
const MAX_SUGGESTIONS: usize = 5;

/// 读误拼源与英文词表，写出 `out`。
pub fn convert(source: &Path, words: &Path, out: &Path) -> Result<(), ConvertError> {
    let word_list = WordList::from_path(words)?;
    let text = std::fs::read_to_string(source)?;
    let mut seen: HashSet<(String, String)> = HashSet::new();
    let mut per_misspelling: HashMap<String, usize> = HashMap::new();
    let mut pairs: Vec<(String, String)> = Vec::new();
    let mut skipped = 0usize;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.split('\t');
        let Some(misspelling) = fields.next().map(str::trim) else {
            continue;
        };
        let Some(suggestion) = fields.next().map(str::trim) else {
            continue;
        };
        // 表头
        if misspelling == "misspelling" && suggestion == "suggestion" {
            continue;
        }
        let misspelling = misspelling.to_ascii_lowercase();
        let suggestion = suggestion.to_ascii_lowercase();
        if misspelling.is_empty()
            || suggestion.is_empty()
            || misspelling == suggestion
            || !misspelling.bytes().all(|b| b.is_ascii_alphabetic())
            || !suggestion.bytes().all(|b| b.is_ascii_alphabetic())
        {
            skipped += 1;
            continue;
        }
        if word_list.get(&suggestion).is_none() {
            skipped += 1;
            continue;
        }
        let used = per_misspelling.entry(misspelling.clone()).or_insert(0);
        if *used >= MAX_SUGGESTIONS {
            skipped += 1;
            continue;
        }
        if !seen.insert((misspelling.clone(), suggestion.clone())) {
            skipped += 1;
            continue;
        }
        *used += 1;
        pairs.push((misspelling, suggestion));
    }
    pairs.sort();
    let mut output =
        String::from("# 由 cloudime-dict-convert english-typos 生成。误拼\\t建议词（都小写）\n");
    for (misspelling, suggestion) in &pairs {
        output.push_str(misspelling);
        output.push('\t');
        output.push_str(suggestion);
        output.push('\n');
    }
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(out, output)?;
    info!(
        path = %out.display(),
        pairs = pairs.len(),
        skipped,
        "英文误拼表写出完成"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_and_deduplicates_suggestions() {
        let root = std::env::temp_dir().join(format!("cloudime-typos-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let words = root.join("english.tsv");
        std::fs::write(
            &words,
            "hello\thello\t1000\nhealth\thealth\t900\nreceive\treceive\t800\n",
        )
        .unwrap();
        let source = root.join("misspellings.tsv");
        std::fs::write(
            &source,
            "misspelling\tsuggestion\tsource\n\
             helo\thello\ttypos\n\
             helo\thello\ttypos\n\
             helo\thealth\ttypos\n\
             helo\tnope\ttypos\n\
             recieve\treceive\ttypos\n\
             a1\thello\ttypos\n",
        )
        .unwrap();
        let out = root.join("english-typos.tsv");
        convert(&source, &words, &out).unwrap();
        let text = std::fs::read_to_string(&out).unwrap();
        let rows: Vec<&str> = text.lines().filter(|line| !line.starts_with('#')).collect();
        assert_eq!(rows, ["helo\thealth", "helo\thello", "recieve\treceive"]);
        let _ = std::fs::remove_dir_all(root);
    }
}
