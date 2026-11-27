//! 英文纠错评测：读 `误拼<TAB>期望建议词`，统计候选里英文纠错结果的 recall@1 / recall@3。

use std::path::Path;

use cloudime_core::{CandidateKind, Engine};

use crate::error::CliError;

/// 一条评测样本。
struct Sample {
    misspelling: String,
    expected: String,
}

/// 跑一遍评测集，返回报告文本。
pub fn run(engine: &mut Engine, path: &Path, show_misses: usize) -> Result<String, CliError> {
    let text = std::fs::read_to_string(path)?;
    let samples = parse(&text);
    let mut top1 = 0usize;
    let mut top3 = 0usize;
    let mut misses = Vec::new();
    for sample in &samples {
        engine.set_input(&sample.misspelling);
        let candidates: Vec<String> = engine
            .query()
            .map(|query| {
                query
                    .candidates
                    .items
                    .into_iter()
                    .filter(|candidate| candidate.kind == CandidateKind::English)
                    .map(|candidate| candidate.text)
                    .collect()
            })
            .unwrap_or_default();
        let position = candidates
            .iter()
            .position(|text| text.eq_ignore_ascii_case(&sample.expected));
        match position {
            Some(0) => {
                top1 += 1;
                top3 += 1;
            }
            Some(1 | 2) => top3 += 1,
            _ => {
                if misses.len() < show_misses {
                    misses.push((
                        sample.misspelling.clone(),
                        sample.expected.clone(),
                        candidates,
                    ));
                }
            }
        }
    }
    let total = samples.len().max(1);
    let mut report = format!(
        "英文纠错评测：{} 条\nrecall@1 = {:.1}%\nrecall@3 = {:.1}%\n",
        samples.len(),
        top1 as f64 * 100.0 / total as f64,
        top3 as f64 * 100.0 / total as f64,
    );
    if !misses.is_empty() {
        report.push_str("\n未命中：\n");
        for (misspelling, expected, candidates) in misses {
            report.push_str(&format!(
                "{misspelling} → {expected}（候选：{}）\n",
                candidates.join(" / ")
            ));
        }
    }
    Ok(report)
}

/// 读评测文件：`误拼<TAB>期望建议词`，忽略 `#` 与表头。
fn parse(text: &str) -> Vec<Sample> {
    let mut samples = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.split('\t');
        let Some(misspelling) = fields
            .next()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        else {
            continue;
        };
        let Some(expected) = fields
            .next()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        else {
            continue;
        };
        if misspelling == "misspelling" && expected == "suggestion" {
            continue;
        }
        samples.push(Sample {
            misspelling: misspelling.to_owned(),
            expected: expected.to_owned(),
        });
    }
    samples
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_samples_and_skips_header_and_comments() {
        let samples = parse("# 注释\nmisspelling\tsuggestion\nhelo\thello\nadress\taddress\n");
        assert_eq!(samples.len(), 2);
        assert_eq!(samples[0].misspelling, "helo");
        assert_eq!(samples[1].expected, "address");
    }
}
