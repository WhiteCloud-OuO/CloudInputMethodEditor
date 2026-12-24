//! 仓颉五代码表转换：Jackchows/Cangjie5 的 `Cangjie5.txt` 与 Rime 的 `cangjie5.stem.dict.yaml`
//! → 方案目录的 `table.tsv` 与 `stem.tsv`；仓颉速成从 `table.tsv` 派生 `quick-table.tsv` 与 `quick-phrases.tsv`。
//!
//! 主码表保留上游行序与同一字的全部地区字形码，编码统一 `a`–`z`、最长 5 码；
//! `table.tsv` 的行序就是同码重码顺序，权重统一为 1，排序交给 `Table` 的源顺序。

use std::collections::HashMap;
use std::fs;
use std::io::{BufWriter, Write};
use std::path::Path;

use cloudime_core::shape::{CodeAlphabet, Table, TableOptions};
use tracing::info;

use crate::error::ConvertError;

/// 仓颉码表转换的编码上限。
pub const MAX_CODE_LENGTH: usize = 5;

/// 读 Jackchows 的 `Cangjie5.txt`，写出方案目录的 `table.tsv`。
pub fn convert_table(source: &Path, out_dir: &Path) -> Result<(), ConvertError> {
    let source = if source.is_dir() {
        source.join("Cangjie5.txt")
    } else {
        source.to_owned()
    };
    let source_text = fs::read_to_string(&source)?;
    let mut rows = Vec::new();
    let mut in_body = false;
    for (number, raw) in source_text.lines().enumerate() {
        let line = raw.trim_end_matches('\r');
        if !in_body {
            if line.starts_with("漢字\t倉頡碼") {
                in_body = true;
            }
            continue;
        }
        if line.starts_with("---") {
            continue;
        }
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.split('\t');
        let Some(text) = fields.next().filter(|text| !text.trim().is_empty()) else {
            // 上游有一个全角空格符号行（zxaa）；`Table` 会把文字 trim 后当空行跳过。
            continue;
        };
        let Some(code) = fields.next().filter(|code| !code.is_empty()) else {
            return Err(ConvertError::Verify(format!(
                "{} 第 {} 行没有编码",
                source.display(),
                number + 1
            )));
        };
        if text.chars().count() != 1 {
            return Err(ConvertError::Verify(format!(
                "{} 第 {} 行不是单个字符：`{text}`",
                source.display(),
                number + 1
            )));
        }
        if code.len() > MAX_CODE_LENGTH || !code.chars().all(|c| c.is_ascii_lowercase()) {
            return Err(ConvertError::Verify(format!(
                "{} 第 {} 行编码不合规：`{code}`",
                source.display(),
                number + 1
            )));
        }
        rows.push((text.to_owned(), code.to_owned()));
    }
    if rows.is_empty() {
        return Err(ConvertError::Verify(format!(
            "{} 没有读到任何码表条目",
            source.display()
        )));
    }
    fs::create_dir_all(out_dir)?;
    let out = out_dir.join("table.tsv");
    let file = fs::File::create(&out)?;
    let mut writer = BufWriter::new(file);
    writeln!(writer, "# 仓颉五代码表")?;
    writeln!(writer, "# 来源：Jackchows/Cangjie5 的 Cangjie5.txt（MIT）")?;
    writeln!(writer, "# 列：编码<TAB>文字<TAB>权重；同一字多码全部保留")?;
    for (text, code) in &rows {
        writeln!(writer, "{code}\t{text}\t1")?;
    }
    writer.flush()?;
    let chars = rows
        .iter()
        .map(|(text, _)| text.as_str())
        .collect::<std::collections::HashSet<_>>()
        .len();
    info!(
        path = %out.display(),
        rows = rows.len(),
        chars,
        "仓颉五代码表写出完成"
    );
    Ok(())
}

/// 读 Rime 的 `cangjie5.stem.dict.yaml`，写出方案目录的 `stem.tsv`（`文字<TAB>尾锚码`）。
pub fn convert_stem(source: &Path, out_dir: &Path) -> Result<(), ConvertError> {
    let source = if source.is_dir() {
        source.join("cangjie5.stem.dict.yaml")
    } else {
        source.to_owned()
    };
    let source_text = fs::read_to_string(&source)?;
    let mut rows = Vec::new();
    let mut in_body = false;
    for (number, raw) in source_text.lines().enumerate() {
        let line = raw.trim_end_matches('\r');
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
        let Some(text) = fields.next().filter(|text| !text.is_empty()) else {
            continue;
        };
        let Some(_code) = fields.next().filter(|code| !code.is_empty()) else {
            continue;
        };
        let Some(stem) = fields.next().filter(|stem| !stem.is_empty()) else {
            continue;
        };
        if text.chars().count() != 1 || !stem.chars().all(|c| c.is_ascii_lowercase() || c == '\'') {
            return Err(ConvertError::Verify(format!(
                "{} 第 {} 行不是合法的尾锚行",
                source.display(),
                number + 1
            )));
        }
        rows.push((text.to_owned(), stem.to_owned()));
    }
    if rows.is_empty() {
        return Err(ConvertError::Verify(format!(
            "{} 没有读到任何尾锚条目",
            source.display()
        )));
    }
    fs::create_dir_all(out_dir)?;
    let out = out_dir.join("stem.tsv");
    let file = fs::File::create(&out)?;
    let mut writer = BufWriter::new(file);
    writeln!(writer, "# 仓颉五代尾锚表（造词尾码）")?;
    writeln!(
        writer,
        "# 来源：rime/rime-cangjie 的 cangjie5.stem.dict.yaml（LGPL-3.0 / GPL）"
    )?;
    writeln!(writer, "# 列：文字<TAB>尾锚码")?;
    for (text, stem) in &rows {
        writeln!(writer, "{text}\t{stem}")?;
    }
    writer.flush()?;
    info!(path = %out.display(), rows = rows.len(), "仓颉尾锚表写出完成");
    Ok(())
}

/// 从云朵中文词库（`.db`）生成仓颉短语码表：按自动造词规则编码 2–10 字纯中文词。
pub fn convert_phrases(
    table_path: &Path,
    stem_path: &Path,
    words_db: &Path,
    out_dir: &Path,
    min_weight: u32,
    max_phrases: usize,
) -> Result<(), ConvertError> {
    let source = fs::read_to_string(table_path)?;
    let options = TableOptions {
        alphabet: CodeAlphabet::default(),
        z_modes: false,
        wildcard: false,
        candidate_dedup: false,
        cangjie: true,
        cangjie_sentence: false,
        ..TableOptions::default()
    };
    let (mut table, problems) = Table::parse_with_options(&source, MAX_CODE_LENGTH, options);
    if !problems.is_empty() {
        tracing::warn!(skipped = problems.len(), first = %problems[0], "仓颉码表有坏行");
    }
    if stem_path.is_file() {
        let stem_source = fs::read_to_string(stem_path)?;
        let problems = table.load_cangjie_stem(&stem_source);
        if !problems.is_empty() {
            tracing::warn!(skipped = problems.len(), first = %problems[0], "仓颉尾锚表有坏行");
        }
    }
    let connection = rusqlite::Connection::open(words_db)?;
    let mut words: Vec<(String, u32)> = Vec::new();
    for table_name in ["words_common", "words_long", "words_place"] {
        let mut statement = connection.prepare(&format!(
            "SELECT text, weight FROM {table_name} \
             WHERE LENGTH(text) BETWEEN 2 AND 10 AND weight >= ?1"
        ))?;
        let rows = statement.query_map([min_weight], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, u32>(1)?))
        })?;
        for row in rows {
            let (text, weight) = row?;
            if text.chars().count() > 10 || !text.chars().all(is_han) {
                continue;
            }
            words.push((text, weight));
        }
    }
    words.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
    if words.len() > max_phrases {
        words.truncate(max_phrases);
    }
    let mut encoded: HashMap<(String, String), u32> = HashMap::new();
    for (text, weight) in &words {
        for code in table.encode_cangjie_phrase(text) {
            if code.is_empty() {
                continue;
            }
            encoded
                .entry((code, text.clone()))
                .and_modify(|current| *current = (*current).max(*weight))
                .or_insert(*weight);
        }
    }
    let mut rows: Vec<(String, String, u32)> = encoded
        .into_iter()
        .map(|((code, text), weight)| (code, text, weight))
        .collect();
    rows.sort_by(|left, right| {
        left.0
            .cmp(&right.0)
            .then_with(|| right.2.cmp(&left.2))
            .then_with(|| left.1.cmp(&right.1))
    });
    fs::create_dir_all(out_dir)?;
    let out = out_dir.join("phrases.tsv");
    let file = fs::File::create(&out)?;
    let mut writer = BufWriter::new(file);
    writeln!(writer, "# 仓颉五代自动造词短语表")?;
    writeln!(
        writer,
        "# 来源：云朵中文词库（万象等，见 WordBank 许可说明）按仓颉规则自动编码"
    )?;
    writeln!(writer, "# 列：编码<TAB>文字<TAB>权重")?;
    for (code, text, weight) in &rows {
        writeln!(writer, "{code}\t{text}\t{weight}")?;
    }
    writer.flush()?;
    info!(
        path = %out.display(),
        words = words.len(),
        rows = rows.len(),
        "仓颉短语码表写出完成"
    );
    Ok(())
}

/// 从仓颉主码表派生速成单字表与短语表：首尾归约、按「码 + 字」去重、单字权重取词库字频。
pub fn convert_quick(
    table_path: &Path,
    words_db: &Path,
    out_dir: &Path,
    min_weight: u32,
    max_phrases: usize,
) -> Result<(), ConvertError> {
    let source = fs::read_to_string(table_path)?;
    let connection = rusqlite::Connection::open(words_db)?;
    let mut char_weights: HashMap<char, u32> = HashMap::new();
    for table_name in ["words_hanzi", "words_rare_char"] {
        let mut statement =
            connection.prepare(&format!("SELECT text, weight FROM {table_name}"))?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, u32>(1)?))
        })?;
        for row in rows {
            let (text, weight) = row?;
            let mut chars = text.chars();
            let Some(ch) = chars.next() else {
                continue;
            };
            if chars.next().is_some() {
                continue;
            }
            let weight = weight.max(1);
            char_weights
                .entry(ch)
                .and_modify(|current| *current = (*current).max(weight))
                .or_insert(weight);
        }
    }
    let mut quick_rows: HashMap<(String, String), u32> = HashMap::new();
    for (number, raw) in source.lines().enumerate() {
        let line = raw.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.split('\t');
        let Some(code) = fields.next().map(str::trim).filter(|code| !code.is_empty()) else {
            continue;
        };
        let Some(text) = fields.next().map(str::trim).filter(|text| !text.is_empty()) else {
            continue;
        };
        if text.chars().count() != 1 {
            return Err(ConvertError::Verify(format!(
                "{} 第 {} 行不是单个字符：`{text}`",
                table_path.display(),
                number + 1
            )));
        }
        let quick = cloudime_core::shape::quick_code(code);
        if quick.is_empty() || quick.len() > 10 || !quick.chars().all(|c| c.is_ascii_lowercase()) {
            return Err(ConvertError::Verify(format!(
                "{} 第 {} 行派生出的速成码不合规：`{quick}`",
                table_path.display(),
                number + 1
            )));
        }
        let weight = text
            .chars()
            .next()
            .map_or(1, |ch| char_weights.get(&ch).copied().unwrap_or(1));
        quick_rows
            .entry((quick, text.to_owned()))
            .and_modify(|current| *current = (*current).max(weight))
            .or_insert(weight);
    }
    if quick_rows.is_empty() {
        return Err(ConvertError::Verify(format!(
            "{} 没有读到任何码表条目",
            table_path.display()
        )));
    }
    let mut rows: Vec<(String, String, u32)> = quick_rows
        .into_iter()
        .map(|((code, text), weight)| (code, text, weight))
        .collect();
    rows.sort_by(|left, right| {
        left.0
            .cmp(&right.0)
            .then_with(|| right.2.cmp(&left.2))
            .then_with(|| left.1.cmp(&right.1))
    });
    fs::create_dir_all(out_dir)?;
    let quick_table_path = out_dir.join("quick-table.tsv");
    let mut writer = BufWriter::new(fs::File::create(&quick_table_path)?);
    writeln!(writer, "# 仓颉速成（首尾码）单字表")?;
    writeln!(
        writer,
        "# 来源：由 table.tsv（Jackchows/Cangjie5，MIT）按首尾规则派生；1–2 码与 z 开头码不归约"
    )?;
    writeln!(
        writer,
        "# 权重：云朵中文词库单字字频（没有记录的字为 1）；同一字的相同速成码已去重"
    )?;
    writeln!(writer, "# 列：编码<TAB>文字<TAB>权重")?;
    let mut chars = std::collections::HashSet::new();
    for (code, text, weight) in &rows {
        chars.insert(text.as_str());
        writeln!(writer, "{code}\t{text}\t{weight}")?;
    }
    writer.flush()?;
    info!(
        path = %quick_table_path.display(),
        rows = rows.len(),
        chars = chars.len(),
        "仓颉速成单字表写出完成"
    );
    let quick_source = fs::read_to_string(&quick_table_path)?;
    let options = TableOptions {
        alphabet: CodeAlphabet::new("abcdefghijklmnopqrstuvwxyz';").unwrap(),
        z_modes: false,
        wildcard: false,
        digits_as_code: false,
        name_plate: false,
        pinyin_v_mode_shortcuts: false,
        candidate_dedup: true,
        cangjie: true,
        cangjie_quick: true,
        cangjie_sentence: true,
        phrase_abbreviation: false,
        ..TableOptions::default()
    };
    let (table, problems) = Table::parse_with_options(&quick_source, 10, options);
    if !problems.is_empty() {
        tracing::warn!(skipped = problems.len(), first = %problems[0], "速成单字表有坏行");
    }
    let mut words: Vec<(String, u32)> = Vec::new();
    for table_name in ["words_common", "words_long", "words_place"] {
        let mut statement = connection.prepare(&format!(
            "SELECT text, weight FROM {table_name} \
             WHERE LENGTH(text) BETWEEN 2 AND 5 AND weight >= ?1"
        ))?;
        let rows = statement.query_map([min_weight], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, u32>(1)?))
        })?;
        for row in rows {
            let (text, weight) = row?;
            if text.chars().count() > 5 || !text.chars().all(is_han) {
                continue;
            }
            words.push((text, weight));
        }
    }
    words.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
    if words.len() > max_phrases {
        words.truncate(max_phrases);
    }
    let mut encoded: HashMap<(String, String), u32> = HashMap::new();
    for (text, weight) in &words {
        for code in table.encode_cangjie_phrase(text) {
            if code.is_empty() || code.len() > 10 {
                continue;
            }
            encoded
                .entry((code, text.clone()))
                .and_modify(|current| *current = (*current).max(*weight))
                .or_insert(*weight);
        }
    }
    let mut rows: Vec<(String, String, u32)> = encoded
        .into_iter()
        .map(|((code, text), weight)| (code, text, weight))
        .collect();
    rows.sort_by(|left, right| {
        left.0
            .cmp(&right.0)
            .then_with(|| right.2.cmp(&left.2))
            .then_with(|| left.1.cmp(&right.1))
    });
    let quick_phrases_path = out_dir.join("quick-phrases.tsv");
    let mut writer = BufWriter::new(fs::File::create(&quick_phrases_path)?);
    writeln!(writer, "# 仓颉速成（首尾码）短语表")?;
    writeln!(
        writer,
        "# 来源：云朵中文词库（万象等，见 WordBank 许可说明）按每字速成码拼接生成（2–5 字）"
    )?;
    writeln!(
        writer,
        "# 单码字后带 ' 的分隔写法与不带分隔的写法都保留；列：编码<TAB>文字<TAB>权重"
    )?;
    for (code, text, weight) in &rows {
        writeln!(writer, "{code}\t{text}\t{weight}")?;
    }
    writer.flush()?;
    info!(
        path = %quick_phrases_path.display(),
        words = words.len(),
        rows = rows.len(),
        "仓颉速成短语表写出完成"
    );
    Ok(())
}

fn is_han(ch: char) -> bool {
    let value = ch as u32;
    (0x4E00..=0x9FFF).contains(&value)
        || (0x3400..=0x4DBF).contains(&value)
        || (0x20000..=0x2FA1F).contains(&value)
        || (0x30000..=0x323AF).contains(&value)
        || value == 0x3007
}
