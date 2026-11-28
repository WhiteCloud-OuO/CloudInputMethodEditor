//! 声笔笔画反查：`bihua.dict.yaml` → 方案目录的 `strokes.tsv`。
//!
//! 笔画用 `a`（折）、`e`（横）、`i`（竖）、`u`（撇）、`o`（捺）表示；码长 1–12。

use std::collections::HashMap;
use std::path::Path;

use tracing::info;

use crate::error::ConvertError;

/// 笔画字符集（顺序对应 sbsrf 的 `bihua`：折横竖撇捺）。
pub const STROKE_ALPHABET: &str = "aeiou";

/// 输出文件名。
pub const STROKES_FILE: &str = "strokes.tsv";

struct Row {
    code: String,
    text: String,
    weight: u32,
}

/// 读 `source_dir/bihua.dict.yaml`，写出 `out_dir/strokes.tsv`。
pub fn convert(source_dir: &Path, out_dir: &Path) -> Result<(), ConvertError> {
    let path = source_dir.join("bihua.dict.yaml");
    let text = std::fs::read_to_string(&path)?;
    let mut rows: Vec<Row> = Vec::new();
    let mut index: HashMap<(String, String), usize> = HashMap::new();
    let mut skipped = 0usize;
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
        if code.len() > 12 || !code.chars().all(|c| STROKE_ALPHABET.contains(c)) {
            skipped += 1;
            continue;
        }
        let code = code.to_owned();
        let weight = fields
            .next()
            .map(str::trim)
            .and_then(|value| value.parse::<u32>().ok())
            .unwrap_or(1)
            .max(1);
        let key = (code.clone(), word.to_owned());
        match index.get(&key).copied() {
            Some(position) => {
                if weight > rows[position].weight {
                    rows[position].weight = weight;
                }
            }
            None => {
                index.insert(key, rows.len());
                rows.push(Row {
                    code,
                    text: word.to_owned(),
                    weight,
                });
            }
        }
    }
    if rows.is_empty() {
        return Err(ConvertError::Verify(format!(
            "{} 里没有可用的笔画条目",
            path.display()
        )));
    }
    std::fs::create_dir_all(out_dir)?;
    let out = out_dir.join(STROKES_FILE);
    let mut output = String::new();
    output.push_str("# 声笔笔画反查表\n");
    output.push_str("# 来源：sbsrf 的 bihua.dict.yaml；a 折 / e 横 / i 竖 / u 撇 / o 捺\n");
    output.push_str("# 列：笔画码<TAB>文字<TAB>权重\n");
    for row in &rows {
        output.push_str(&row.code);
        output.push('\t');
        output.push_str(&row.text);
        output.push('\t');
        output.push_str(&row.weight.to_string());
        output.push('\n');
    }
    std::fs::write(&out, output)?;
    info!(path = %out.display(), rows = rows.len(), skipped, "笔画反查表写出完成");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_stroke_codes_and_rejects_other_chars() {
        let root = std::env::temp_dir().join(format!("cloudime-strokes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let source = root.join("sbsrf");
        let out = root.join("out");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(
            source.join("bihua.dict.yaml"),
            "---\n...\n乛\ta\n经\taa\n丝\taaa\n坏\tuuuz\n",
        )
        .unwrap();
        convert(&source, &out).unwrap();
        let text = std::fs::read_to_string(out.join(STROKES_FILE)).unwrap();
        let rows: Vec<&str> = text.lines().filter(|line| !line.starts_with('#')).collect();
        assert_eq!(rows, ["a\t乛\t1", "aa\t经\t1", "aaa\t丝\t1"]);
        let _ = std::fs::remove_dir_all(root);
    }
}
