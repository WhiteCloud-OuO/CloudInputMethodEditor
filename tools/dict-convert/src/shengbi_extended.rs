//! 声笔飞单大写词：`sbfm.extended.dict.yaml` → 4 码前缀表。
//!
//! 飞单的大写第二 / 第三码按前 4 码匹配 `sbfm.extended` 的 6 码词条，再按词长过滤：
//! 第二码大写保留 4 字及以上，第三码大写保留 2–3 字。这里把 6 码压成 4 码前缀，
//! 输出 `code4<TAB>文字<TAB>权重`，按 `code4`、权重降序排好，运行时做紧凑索引。

use std::collections::HashMap;
use std::path::Path;

use tracing::info;

use crate::error::ConvertError;

/// 输出文件名（放在方案目录，由安装包 `shengbi\shengbi-feidan\*` 一起带走）。
pub const EXTENDED_FILE: &str = "extended.tsv";

/// 一个 4 码前缀 + 文字。
struct Row {
    code: String,
    text: String,
    weight: u32,
}

/// 读 `source_dir/file_name`（默认 `sbfm.extended.dict.yaml`），写出 `out_dir/extended.tsv`。
pub fn convert(source_dir: &Path, file_name: &str, out_dir: &Path) -> Result<(), ConvertError> {
    let path = source_dir.join(file_name);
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
        if code.len() < 4 || !code.bytes().all(|byte| byte.is_ascii_lowercase()) {
            skipped += 1;
            continue;
        }
        let weight = match fields.next().map(str::trim) {
            Some(value) if !value.is_empty() => value.parse::<u32>().unwrap_or(0),
            _ => 0,
        };
        let code = code[..4].to_owned();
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
            "{} 里没有可用的 extended 词条",
            path.display()
        )));
    }
    rows.sort_by(|left, right| {
        left.code
            .cmp(&right.code)
            .then_with(|| right.weight.cmp(&left.weight))
            .then_with(|| left.text.cmp(&right.text))
    });
    std::fs::create_dir_all(out_dir)?;
    let out = out_dir.join(EXTENDED_FILE);
    let mut output = String::new();
    output.push_str("# 声笔飞单大写词 4 码前缀表\n");
    output.push_str("# 来源：sbsrf 的 sbfm.extended.dict.yaml（6 码取前 4 码）\n");
    output.push_str("# 列：code4<TAB>文字<TAB>权重\n");
    for row in &rows {
        output.push_str(&row.code);
        output.push('\t');
        output.push_str(&row.text);
        output.push('\t');
        output.push_str(&row.weight.to_string());
        output.push('\n');
    }
    std::fs::write(&out, output)?;
    info!(
        path = %out.display(),
        rows = rows.len(),
        skipped,
        "声笔飞单 extended 前缀表写出完成"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_four_code_prefix_and_deduplicates() {
        let root =
            std::env::temp_dir().join(format!("cloudime-shengbi-ext-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let source = root.join("sbsrf");
        let out = root.join("out");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(
            source.join("sbfm.extended.dict.yaml"),
            "---\nname: sbfm\n...\n计算机\tjsjmoa\t44\n编码\tbjmsaa\t11\n编辑\tbjjcaa\t20\n编辑\tbjjcaa\t30\n坏\tbad\t1\n",
        )
        .unwrap();
        convert(&source, "sbfm.extended.dict.yaml", &out).unwrap();
        let text = std::fs::read_to_string(out.join(EXTENDED_FILE)).unwrap();
        let rows: Vec<&str> = text.lines().filter(|line| !line.starts_with('#')).collect();
        assert_eq!(
            rows,
            ["bjjc\t编辑\t30", "bjms\t编码\t11", "jsjm\t计算机\t44"]
        );
        let _ = std::fs::remove_dir_all(root);
    }
}
