//! 声笔飞天：`sbsrf/sbft.dict.yaml` → 方案目录的 `table.tsv`。
//!
//! 飞天的单字与飞码 / 飞单共用编码，最长 10 码；基础表保留 1–10 码，
//! 4 码以上的扩展词表由 `shengbi-extended` 单独生成。

use std::collections::HashMap;
use std::path::Path;

use cloudime_core::shape::CodeAlphabet;
use tracing::{info, warn};

use crate::error::ConvertError;

/// 飞天的编码字符集：字母、数字、分号（数选字词）。
pub const FEITIAN_ALPHABET: &str = "abcdefghijklmnopqrstuvwxyz0123456789;'";

/// 输出文件名。
pub const TABLE_FILE: &str = "table.tsv";

struct Row {
    text: String,
    code: String,
    weight: u32,
}

/// 读 `source_dir/sbft.dict.yaml`，写出 `out_dir/table.tsv`。
pub fn convert(source_dir: &Path, out_dir: &Path) -> Result<(), ConvertError> {
    let path = source_dir.join("sbft.dict.yaml");
    let text = std::fs::read_to_string(&path)?;
    let alphabet = CodeAlphabet::new(FEITIAN_ALPHABET).expect("飞天字符集写死必须合法");
    let mut rows: Vec<Row> = Vec::new();
    let mut index: HashMap<(String, String), usize> = HashMap::new();
    let mut skipped = 0usize;
    let mut first_problem = None;
    let mut longest = 0usize;
    let mut in_body = false;
    for line in text.lines() {
        let line = line.trim();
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
        let Some(word) = fields.next().map(str::trim).filter(|word| !word.is_empty()) else {
            skipped += 1;
            continue;
        };
        let Some(code) = fields.next().map(str::trim).filter(|code| !code.is_empty()) else {
            skipped += 1;
            continue;
        };
        if code.len() > 10 || !code.chars().all(|c| alphabet.accepts(c)) {
            skipped += 1;
            first_problem.get_or_insert(format!(
                "编码 `{code}` 只认 `{}`、1–10 位",
                alphabet.as_str()
            ));
            continue;
        }
        let weight = fields
            .next()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .and_then(|value| value.parse::<u32>().ok())
            .unwrap_or(1)
            .max(1);
        longest = longest.max(code.len());
        let key = (word.to_owned(), code.to_owned());
        match index.get(&key).copied() {
            Some(position) => {
                if weight > rows[position].weight {
                    rows[position].weight = weight;
                }
            }
            None => {
                index.insert(key, rows.len());
                rows.push(Row {
                    text: word.to_owned(),
                    code: code.to_owned(),
                    weight,
                });
            }
        }
    }
    if rows.is_empty() {
        return Err(ConvertError::Verify(format!(
            "{} 里没有可用的飞天词条",
            path.display()
        )));
    }
    if skipped > 0 {
        warn!(
            skipped,
            first = first_problem.as_deref().unwrap_or("-"),
            "飞天词典有跳过的行"
        );
    }
    std::fs::create_dir_all(out_dir)?;
    let out = out_dir.join(TABLE_FILE);
    let mut output = String::new();
    output.push_str("# 声笔飞天 11.0 码表\n");
    output.push_str("# 来源：sbsrf 的 sbft.dict.yaml\n");
    output.push_str(&format!(
        "# 共 {} 条，{} 个文字；编码字符集 `{}`；最长 {} 码\n",
        rows.len(),
        rows.iter()
            .map(|row| row.text.as_str())
            .collect::<std::collections::HashSet<_>>()
            .len(),
        FEITIAN_ALPHABET,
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
    info!(path = %out.display(), rows = rows.len(), skipped, "飞天基础表写出完成");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_base_rows_with_long_codes_and_digits() {
        let root = std::env::temp_dir().join(format!("cloudime-feitian-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let source = root.join("sbsrf");
        let out = root.join("out");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(
            source.join("sbft.dict.yaml"),
            "---\nname: sbft\n...\n的\td\t18680622\n一\ty\t0\n数选\tj3\t0\n长\tabcdefghij\t5\n坏\tabcdefghijk\t1\n",
        )
        .unwrap();
        convert(&source, &out).unwrap();
        let text = std::fs::read_to_string(out.join(TABLE_FILE)).unwrap();
        let rows: Vec<&str> = text.lines().filter(|line| !line.starts_with('#')).collect();
        assert_eq!(
            rows,
            [
                "d\t的\t18680622",
                "y\t一\t1",
                "j3\t数选\t1",
                "abcdefghij\t长\t5"
            ]
        );
        let _ = std::fs::remove_dir_all(root);
    }
}
