//! 声笔反查表：`sbfc.dict.yaml` + `lua/sbxlm/radicals.txt` → `reverse.tsv`。
//!
//! 输出 `文字<TAB>声笔码<TAB>部首`，同一文字有多条声笔码时取权重最高的一条。

use std::collections::HashMap;
use std::path::Path;

use tracing::info;

use crate::error::ConvertError;

/// 输出文件名（放在方案目录）。
pub const REVERSE_FILE: &str = "reverse.tsv";

struct Row {
    code: String,
    text: String,
    weight: u32,
}

/// 读 `sbsrf/sbfc.dict.yaml` 与 `sbsrf/lua/sbxlm/radicals.txt`，写出 `out_dir/reverse.tsv`。
pub fn convert(source_dir: &Path, out_dir: &Path) -> Result<(), ConvertError> {
    let radicals = read_radicals(&source_dir.join("lua/sbxlm/radicals.txt"))?;
    let text = std::fs::read_to_string(source_dir.join("sbfc.dict.yaml"))?;
    let mut rows: Vec<Row> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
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
            continue;
        };
        let Some(code) = fields.next().map(str::trim).filter(|code| !code.is_empty()) else {
            continue;
        };
        let weight = fields
            .next()
            .map(str::trim)
            .and_then(|value| value.parse::<u32>().ok())
            .unwrap_or(0);
        match index.get(word).copied() {
            Some(position) => {
                if weight > rows[position].weight {
                    rows[position].weight = weight;
                    rows[position].code = code.to_owned();
                }
            }
            None => {
                index.insert(word.to_owned(), rows.len());
                rows.push(Row {
                    code: code.to_owned(),
                    text: word.to_owned(),
                    weight,
                });
            }
        }
    }
    if rows.is_empty() {
        return Err(ConvertError::Verify(format!(
            "{} 里没有可用的 sbfc 反查条目",
            source_dir.display()
        )));
    }
    std::fs::create_dir_all(out_dir)?;
    let out = out_dir.join(REVERSE_FILE);
    let mut output = String::new();
    output.push_str("# 声笔反查表（sbfc 码 + 部首）\n");
    output.push_str("# 来源：sbsrf 的 sbfc.dict.yaml、lua/sbxlm/radicals.txt\n");
    output.push_str("# 列：文字<TAB>声笔码<TAB>部首\n");
    for row in &rows {
        output.push_str(&row.text);
        output.push('\t');
        output.push_str(&row.code);
        output.push('\t');
        if let Some(radical) = radicals.get(&row.text) {
            output.push_str(radical);
        }
        output.push('\n');
    }
    std::fs::write(&out, output)?;
    info!(path = %out.display(), rows = rows.len(), "声笔反查表写出完成");
    Ok(())
}

fn read_radicals(path: &Path) -> Result<HashMap<String, String>, ConvertError> {
    let text = std::fs::read_to_string(path)?;
    let mut radicals = HashMap::new();
    for line in text.lines() {
        let mut fields = line.split('\t');
        let Some(text) = fields.next().map(str::trim).filter(|text| !text.is_empty()) else {
            continue;
        };
        let Some(radical) = fields
            .next()
            .map(str::trim)
            .filter(|radical| !radical.is_empty())
        else {
            continue;
        };
        radicals.insert(text.to_owned(), radical.to_owned());
    }
    Ok(radicals)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_highest_weight_code_and_joins_radical() {
        let root = std::env::temp_dir().join(format!("cloudime-sbrev-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let source = root.join("sbsrf");
        let out = root.join("out");
        std::fs::create_dir_all(source.join("lua/sbxlm")).unwrap();
        std::fs::write(source.join("lua/sbxlm/radicals.txt"), "防\t阝\n房\t户\n").unwrap();
        std::fs::write(
            source.join("sbfc.dict.yaml"),
            "---\n...\n防\tfaio\t4\n防\tfvo\t80\n房\tfoae\t20\n",
        )
        .unwrap();
        convert(&source, &out).unwrap();
        let text = std::fs::read_to_string(out.join(REVERSE_FILE)).unwrap();
        let rows: Vec<&str> = text.lines().filter(|line| !line.starts_with('#')).collect();
        assert_eq!(rows, ["防\tfvo\t阝", "房\tfoae\t户"]);
        let _ = std::fs::remove_dir_all(root);
    }
}
