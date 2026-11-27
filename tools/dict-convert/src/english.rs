//! 英文词表：每行 `词\t编码[\t…]`（表头行、YAML 头这类没有制表符或编码不是字母的行自然跳过），`#` 为注释。只收纯字母的词。
//!
//! 多个输入文件时：同一文件内同一编码**先到先得**（数据包按常用度排序，第一个就是最常用的写法），
//! 后面的文件可以**覆盖**前面已经收过的编码——展示写法补充表（`07_display_forms.tsv`：`Windows` / `GitHub` / `VSCode`）
//! 就是靠这条覆盖全小写的普通词形，而不动别的词的顺序。

use std::collections::{HashMap, HashSet};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use crate::error::ConvertError;

/// 技术词没有 wordfreq 词频时给的底值（Zipf 1.0 × 1000），避免 `kubectl` 一类词沉底。
pub const DEFAULT_TECH_FLOOR: u32 = 1000;

/// `frequency` 是可选的 `编码\t词频` 表，有就写进第三列。
pub fn convert_with_tech(
    inputs: &[PathBuf],
    frequency: Option<&Path>,
    tech: &[PathBuf],
    tech_floor: u32,
    output: &Path,
) -> Result<(), ConvertError> {
    let frequencies: HashMap<String, u32> = match frequency {
        Some(path) => std::fs::read_to_string(path)?
            .lines()
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .filter_map(|l| {
                let (code, count) = l.split_once('\t')?;
                Some((code.to_owned(), count.trim().parse().ok()?))
            })
            .collect(),
        None => HashMap::new(),
    };
    // 编码 → 在 `rows` 里的下标；`rows` 按首次出现的顺序，输出顺序与输入一致
    let mut index_by_code: HashMap<String, usize> = HashMap::new();
    let mut rows: Vec<(String, String)> = Vec::new();
    let mut tech_codes: HashSet<String> = HashSet::new();
    for path in inputs {
        let before = rows.len();
        let is_tech = tech.iter().any(|tech| tech == path);
        let mut seen_in_file: HashSet<String> = HashSet::new();
        for raw in std::fs::read_to_string(path)?.lines() {
            let line = raw.trim_end();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut fields = line.split('\t');
            let word = fields.next().unwrap_or_default().trim();
            let Some(code) = fields.next().map(str::trim) else {
                continue;
            };
            // 数据包的表头：`word\tkey\tfrequency_level\t…`
            if word == "word" && code == "key" {
                continue;
            }
            let code = code.to_ascii_lowercase();
            if word.is_empty() || !word.bytes().all(|b| b.is_ascii_alphabetic()) {
                continue;
            }
            if is_tech {
                tech_codes.insert(code.clone());
            }
            // 同一文件内先到先得（数据包按常用度排序）
            if !seen_in_file.insert(code.clone()) {
                continue;
            }
            match index_by_code.get(&code) {
                // 后面的文件覆盖前面的：展示写法补充表用这条把 `windows` 顶成 `Windows`
                Some(&index) => rows[index].0 = word.to_owned(),
                None => {
                    index_by_code.insert(code.clone(), rows.len());
                    rows.push((word.to_owned(), code));
                }
            }
        }
        tracing::info!(path = %path.display(), entries = rows.len() - before, "已读取");
    }
    let mut file = BufWriter::new(std::fs::File::create(output)?);
    writeln!(
        file,
        "# 由 cloudime-dict-convert english 生成。词\\t编码\\t词频（wordfreq 的 Zipf 频率 ×1000）"
    )?;
    for (word, code) in &rows {
        let count = frequencies.get(code).copied().unwrap_or(0);
        let count = if count == 0 && tech_codes.contains(code) {
            tech_floor
        } else {
            count
        };
        writeln!(file, "{word}\t{code}\t{count}")?;
    }
    file.flush()?;
    tracing::info!(path = %output.display(), entries = rows.len(), "写出完成");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(name: &str, body: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("cloudime-english-{}-{name}", std::process::id()));
        std::fs::write(&path, body).unwrap();
        path
    }

    fn converted(tag: &str, inputs: &[PathBuf]) -> Vec<(String, String)> {
        let out = std::env::temp_dir().join(format!(
            "cloudime-english-{}-{tag}-out.tsv",
            std::process::id()
        ));
        convert_with_tech(inputs, None, &[], DEFAULT_TECH_FLOOR, &out).unwrap();
        let text = std::fs::read_to_string(&out).unwrap();
        let rows: Vec<(String, String)> = text
            .lines()
            .filter(|l| !l.starts_with('#'))
            .filter_map(|l| {
                let mut fields = l.split('\t');
                Some((fields.next()?.to_owned(), fields.next()?.to_owned()))
            })
            .collect();
        std::fs::remove_file(out).unwrap();
        rows
    }

    #[test]
    fn skips_the_header_and_keeps_first_seen_casing_within_a_file() {
        let a = write(
            "a.tsv",
            "word\tkey\tfrequency_level\nwindows\twindows\t35\nWindows\twindows\t50\nact\tact\t5300\n",
        );
        let rows = converted("header", std::slice::from_ref(&a));
        std::fs::remove_file(a).unwrap();
        // 表头不进来；同一文件内先到先得，`windows` 保持小写、`act` 的小写写法也没被 `ACT` 顶掉
        assert_eq!(
            rows,
            [
                ("windows".to_owned(), "windows".to_owned()),
                ("act".to_owned(), "act".to_owned())
            ]
        );
    }

    #[test]
    fn later_files_override_and_reuse_the_existing_position() {
        let a = write("a2.tsv", "windows\twindows\nact\tact\n");
        let b = write("b2.tsv", "word\tkey\nWindows\twindows\nVSCode\tvscode\n");
        let rows = converted("override", &[a.clone(), b.clone()]);
        std::fs::remove_file(a).unwrap();
        std::fs::remove_file(b).unwrap();
        // 覆盖保持原来的位置与顺序，新编码追加在后
        assert_eq!(
            rows,
            [
                ("Windows".to_owned(), "windows".to_owned()),
                ("act".to_owned(), "act".to_owned()),
                ("VSCode".to_owned(), "vscode".to_owned()),
            ]
        );
    }

    #[test]
    fn tech_floor_only_fills_zero_frequency_tech_codes() {
        let common = write(
            "common-tech.tsv",
            "hello\thello\nkubectl\tkubectl\nrare\trare\n",
        );
        let tech = write("tech-terms.tsv", "kubectl\tkubectl\nvscode\tvscode\n");
        let frequency = write("frequency-tech.tsv", "hello\t5000\nvscode\t1190\n");
        let out = std::env::temp_dir().join(format!(
            "cloudime-english-{}-tech-out.tsv",
            std::process::id()
        ));
        convert_with_tech(
            &[common.clone(), tech.clone()],
            Some(&frequency),
            std::slice::from_ref(&tech),
            1000,
            &out,
        )
        .unwrap();
        let text = std::fs::read_to_string(&out).unwrap();
        let counts: HashMap<&str, u32> = text
            .lines()
            .filter(|line| !line.starts_with('#'))
            .filter_map(|line| {
                let mut fields = line.split('\t');
                let _word = fields.next()?;
                Some((fields.next()?, fields.next()?.parse().ok()?))
            })
            .collect();
        assert_eq!(counts["hello"], 5000);
        assert_eq!(counts["kubectl"], 1000, "技术词没有词频时补底值");
        assert_eq!(counts["vscode"], 1190, "已有词频不被底值覆盖");
        assert_eq!(counts["rare"], 0, "非技术词不补底值");
        std::fs::remove_file(common).unwrap();
        std::fs::remove_file(tech).unwrap();
        std::fs::remove_file(frequency).unwrap();
        std::fs::remove_file(out).unwrap();
    }
}
