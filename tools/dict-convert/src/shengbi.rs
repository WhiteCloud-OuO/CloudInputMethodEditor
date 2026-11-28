//! 声笔飞单：`sbsrf` 的 `sbfd.dict.yaml` + `sbf.dict.yaml` → 方案目录的 `table.tsv`。
//!
//! 两个文件都是 Rime 词典：YAML 头到 `...` 之后是 `文字<TAB>编码<TAB>权重[<TAB>stem]`。
//! 只保留 beta.1 需要的 `文字 / 编码 / 权重`：权重 0 写成 1，同一 `(文字, 编码)` 取最大权重，
//! 源文件顺序作为同权重的排序依据；不套用 Rime encoder，词组直接用源文件里的编码。

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use cloudime_core::shape::CodeAlphabet;
use tracing::{info, warn};

use crate::error::ConvertError;

/// 声笔飞单的编码字符集：小写字母、撇号、分号、逗号、点、斜杠、数字。
pub const SHENGBI_ALPHABET: &str = "abcdefghijklmnopqrstuvwxyz';,./0123456789";

/// 一个源文件。
const SOURCES: [&str; 2] = ["sbfd.dict.yaml", "sbf.dict.yaml"];

/// 输出文件名（方案目录里的码表）。
pub const TABLE_FILE: &str = "table.tsv";

/// 输出文件名（文字 → 其它编码，候选提示用）。
pub const HINTS_FILE: &str = "hints.tsv";

/// 一行码表。
struct Row {
    text: String,
    code: String,
    weight: u32,
}

/// 读 `source_dir` 下的两个声笔词典，写出 `out_dir/table.tsv`。
pub fn convert(
    source_dir: &Path,
    out_dir: &Path,
    max_code_length: usize,
) -> Result<(), ConvertError> {
    let max_code_length = max_code_length.max(1);
    let alphabet = CodeAlphabet::new(SHENGBI_ALPHABET).expect("声笔字符集写死在代码里，必须合法");
    let mut rows: Vec<Row> = Vec::new();
    let mut index: HashMap<(String, String), usize> = HashMap::new();
    let mut hints: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut skipped = 0usize;
    let mut first_problem: Option<String> = None;
    let mut longest = 0usize;

    for name in SOURCES {
        let path = source_dir.join(name);
        let text = std::fs::read_to_string(&path)?;
        let (file_rows, file_skipped, file_problem, file_longest) = parse_file(
            &text,
            max_code_length,
            &alphabet,
            &mut index,
            &mut rows,
            &mut hints,
        );
        info!(
            path = %path.display(),
            rows = file_rows,
            skipped = file_skipped,
            "已读入声笔词典"
        );
        skipped += file_skipped;
        if first_problem.is_none() {
            first_problem = file_problem;
        }
        longest = longest.max(file_longest);
    }

    if rows.is_empty() {
        return Err(ConvertError::Verify(format!(
            "声笔码表 {} 里一条能用的条目都没有",
            source_dir.display()
        )));
    }
    if skipped > 0 {
        warn!(
            skipped,
            first = first_problem.as_deref().unwrap_or("-"),
            "声笔词典里有格式不对的行，已跳过"
        );
    }

    std::fs::create_dir_all(out_dir)?;
    let out = out_dir.join(TABLE_FILE);
    let mut output = String::new();
    output.push_str("# 声笔飞单 11.0 码表\n");
    output.push_str("# 来源：sbsrf 的 sbfd.dict.yaml + sbf.dict.yaml\n");
    output.push_str(&format!(
        "# 共 {} 条，{} 个文字；编码字符集 `{}`；最长 {} 码\n",
        rows.len(),
        rows.iter()
            .map(|row| row.text.as_str())
            .collect::<std::collections::HashSet<_>>()
            .len(),
        SHENGBI_ALPHABET,
        longest
    ));
    output.push_str("# 列：编码<TAB>文字<TAB>权重\n");
    for row in &rows {
        output.push_str(&row.code);
        output.push('\t');
        output.push_str(&row.text);
        output.push('\t');
        output.push_str(&row.weight.to_string());
        output.push('\n');
    }
    std::fs::write(&out, output)?;
    write_hints(out_dir, &hints)?;
    info!(
        path = %out.display(),
        rows = rows.len(),
        skipped,
        "声笔飞单码表写出完成"
    );
    Ok(())
}

/// 写 `hints.tsv`：文字 → 它在词典里的所有编码（主码 / stem / 声声词 / 数选码）。
fn write_hints(
    out_dir: &Path,
    hints: &BTreeMap<String, BTreeSet<String>>,
) -> Result<(), ConvertError> {
    let out = out_dir.join(HINTS_FILE);
    let mut output = String::new();
    output.push_str("# 声笔提示表：文字<TAB>码（空格分隔）\n");
    output.push_str("# 用于在候选右侧提示缩减码 / 声声词；由词典的 code 与 stem 列聚合\n");
    for (text, codes) in hints {
        if codes.is_empty() {
            continue;
        }
        output.push_str(text);
        output.push('\t');
        for (index, code) in codes.iter().enumerate() {
            if index > 0 {
                output.push(' ');
            }
            output.push_str(code);
        }
        output.push('\n');
    }
    std::fs::write(&out, output)?;
    info!(
        path = %out.display(),
        entries = hints.len(),
        "声笔提示表写出完成"
    );
    Ok(())
}

/// 解析一个词典，返回（本文件新增 / 更新的条数、跳过行数、第一条问题、最长编码）。
fn parse_file(
    source: &str,
    max_code_length: usize,
    alphabet: &CodeAlphabet,
    index: &mut HashMap<(String, String), usize>,
    rows: &mut Vec<Row>,
    hints: &mut BTreeMap<String, BTreeSet<String>>,
) -> (usize, usize, Option<String>, usize) {
    let mut skipped = 0usize;
    let mut first_problem = None;
    let mut changed = 0usize;
    let mut longest = 0usize;
    let mut in_body = false;
    for (number, raw) in source.lines().enumerate() {
        let line = raw.trim();
        if !in_body {
            if line == "..." {
                in_body = true;
            }
            continue;
        }
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.split('\t');
        let Some(text) = fields.next().map(str::trim).filter(|text| !text.is_empty()) else {
            skipped += 1;
            first_problem.get_or_insert_with(|| format!("第 {} 行：没有文字", number + 1));
            continue;
        };
        let Some(code) = fields.next().map(str::trim).filter(|code| !code.is_empty()) else {
            skipped += 1;
            first_problem.get_or_insert_with(|| format!("第 {} 行：没有编码", number + 1));
            continue;
        };
        if !code.chars().all(|c| alphabet.accepts(c)) || code.len() > max_code_length {
            skipped += 1;
            first_problem.get_or_insert_with(|| {
                format!(
                    "第 {} 行：编码 `{code}` 只认 `{}`、1–{max_code_length} 位",
                    number + 1,
                    alphabet.as_str()
                )
            });
            continue;
        }
        let weight = match fields.next().map(str::trim) {
            Some(value) if !value.is_empty() => match value.parse::<u32>() {
                Ok(weight) => weight,
                Err(_) => {
                    skipped += 1;
                    first_problem.get_or_insert_with(|| {
                        format!("第 {} 行：权重 `{value}` 不是非负整数", number + 1)
                    });
                    continue;
                }
            },
            _ => 1,
        };
        let weight = weight.max(1);
        longest = longest.max(code.len());
        let hints_for_text = hints.entry(text.to_owned()).or_default();
        hints_for_text.insert(code.to_owned());
        if let Some(stem) = fields.next().map(str::trim)
            && !stem.is_empty()
            && stem.len() <= max_code_length
            && stem.chars().all(|c| alphabet.accepts(c))
        {
            hints_for_text.insert(stem.to_owned());
        }
        let key = (text.to_owned(), code.to_owned());
        match index.get(&key).copied() {
            Some(position) => {
                if weight > rows[position].weight {
                    rows[position].weight = weight;
                    changed += 1;
                }
            }
            None => {
                index.insert(key, rows.len());
                rows.push(Row {
                    text: text.to_owned(),
                    code: code.to_owned(),
                    weight,
                });
                changed += 1;
            }
        }
    }
    (changed, skipped, first_problem, longest)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_source(dir: &Path, name: &str, body: &str) {
        std::fs::write(dir.join(name), body).unwrap();
    }

    #[test]
    fn converts_weights_symbols_and_duplicates() {
        let root = std::env::temp_dir().join(format!("cloudime-shengbi-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let source = root.join("sbsrf");
        let out = root.join("out");
        std::fs::create_dir_all(&source).unwrap();
        write_source(
            &source,
            "sbfd.dict.yaml",
            "---\nname: sbfd\n...\n的\td\t18680622\n一\ty\t0\n巴\tb'\t0\n",
        );
        write_source(
            &source,
            "sbf.dict.yaml",
            "---\nname: sbf\n...\n边缘\tb'a\t0\n报纸\tb,a\t0\n巴\tb'\t9\n坏\tA\t1\n超长\tabcde\t1\n",
        );

        convert(&source, &out, 4).unwrap();
        let table = std::fs::read_to_string(out.join(TABLE_FILE)).unwrap();
        let rows: Vec<&str> = table
            .lines()
            .filter(|line| !line.starts_with('#'))
            .collect();
        assert_eq!(
            rows,
            [
                "d\t的\t18680622",
                "y\t一\t1",
                "b'\t巴\t9",
                "b'a\t边缘\t1",
                "b,a\t报纸\t1"
            ]
        );
        let hints = std::fs::read_to_string(out.join(HINTS_FILE)).unwrap();
        let hints: Vec<&str> = hints
            .lines()
            .filter(|line| !line.starts_with('#'))
            .collect();
        assert_eq!(
            hints,
            ["一\ty", "巴\tb'", "报纸\tb,a", "的\td", "边缘\tb'a"]
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_empty_source_is_an_error() {
        let root =
            std::env::temp_dir().join(format!("cloudime-shengbi-empty-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let source = root.join("sbsrf");
        let out = root.join("out");
        std::fs::create_dir_all(&source).unwrap();
        write_source(&source, "sbfd.dict.yaml", "---\nname: sbfd\n...\n");
        write_source(&source, "sbf.dict.yaml", "---\nname: sbf\n...\n");
        assert!(convert(&source, &out, 4).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
