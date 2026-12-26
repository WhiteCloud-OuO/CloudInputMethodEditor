//! 导入第三方词库：云朵 `.qj` / `.tsv` / `.txt`、Rime `.dict.yaml`、搜狗 `.scel`、百度 `.bcd`
//! → 云朵 `.db`（7 张分类表，直接放进 `WordBank\` 就能加载）。
//!
//! 设置页「导入词库」选到非 `.db` 的文件时自动调这里。几条规矩：
//! - 只收中文词条（英文词条没有云朵的英文编码，跳过），词与拼音按 `Dictionary::parse` 的规矩规范化；
//! - 权重统一抬到 ≥ 100：引擎把权重 < 100 的词当生僻项，默认不显示，用户导入的词不该「导进来却看不见」；
//! - 源里没有拼音的（纯词表、两列「词 + 权重」）用 `--lookup` 给的词库补拼音，补不上就跳过并计数。

use std::collections::HashMap;
use std::path::Path;

use cloudime_dictionary::Dictionary;
use cloudime_format::Metadata;

use crate::error::ConvertError;

/// 低于这个权重的词会被引擎打进稀有组（默认不显示），导入时一律抬上来。
const MIN_WEIGHT: u32 = 100;

/// 百度分类词库（`.bcd`）的声母表，索引即文件里的声母编号。
const BCD_INITIALS: [&str; 24] = [
    "c", "d", "b", "f", "g", "h", "ch", "j", "k", "l", "m", "n", "", "p", "q", "r", "s", "t", "sh",
    "zh", "w", "x", "y", "z",
];

/// `.bcd` 的韵母表，索引即文件里的韵母编号。
const BCD_FINALS: [&str; 33] = [
    "uang", "iang", "iong", "ang", "eng", "ian", "iao", "ing", "ong", "uai", "uan", "ai", "an",
    "ao", "ei", "en", "er", "ua", "ie", "in", "iu", "ou", "ia", "ue", "ui", "un", "uo", "a", "e",
    "i", "o", "u", "v",
];

/// 一条待写出的词目。
struct Entry {
    text: String,
    pinyin: String,
    weight: u32,
}

/// 转换一个文件并写出 `.db`。
pub fn convert(
    input: &Path,
    out: Option<&Path>,
    default_weight: u32,
    lookup: Option<&Path>,
) -> Result<(), ConvertError> {
    let lookup = lookup.map(load_lookup).transpose()?;
    let (name, entries, skipped) = match kind_of(input) {
        Kind::Qj => from_qj(input)?,
        Kind::Scel => from_scel(&read(input)?, default_weight)?,
        Kind::Bcd => from_bcd(&read(input)?)?,
        Kind::Rime => from_text(
            &decode(&read(input)?),
            true,
            default_weight,
            lookup.as_ref(),
        ),
        Kind::Text => from_text(
            &decode(&read(input)?),
            false,
            default_weight,
            lookup.as_ref(),
        ),
    };
    if entries.is_empty() {
        return Err(ConvertError::Verify(format!(
            "{} 里没有能用的中文词条（{} 条没有拼音或不是中文，已跳过）",
            input.display(),
            skipped
        )));
    }
    let mut tsv = String::with_capacity(entries.len() * 24);
    for entry in &entries {
        tsv.push_str(&entry.text);
        tsv.push('\t');
        tsv.push_str(&entry.pinyin);
        tsv.push('\t');
        tsv.push_str(&entry.weight.to_string());
        tsv.push('\n');
    }
    let dictionary = Dictionary::parse(&tsv)?;
    let out = out
        .map(Path::to_path_buf)
        .unwrap_or_else(|| input.with_extension("db"));
    let metadata = Metadata {
        name: name.unwrap_or_else(|| stem(input)),
        source: input
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .to_owned(),
        generator: format!("cloudime-dict-convert {}", env!("CARGO_PKG_VERSION")),
        ..Metadata::default()
    };
    dictionary.write_db(&out, &metadata)?;
    tracing::info!(
        out = %out.display(),
        entries = dictionary.len(),
        skipped,
        "已转换第三方词库"
    );
    Ok(())
}

/// 源文件按其扩展名对应的格式。
enum Kind {
    /// 云朵的 `.qj` 词库容器。
    Qj,
    /// 搜狗细胞词库。
    Scel,
    /// 百度分类词库（`.bcd` / `.bdict`）。
    Bcd,
    /// Rime `.dict.yaml`。
    Rime,
    /// 制表符分隔的文本（`.tsv` / `.txt`）。
    Text,
}

/// 按扩展名认格式；认不出的一律当文本试。
fn kind_of(path: &Path) -> Kind {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "qj" => Kind::Qj,
        "scel" | "qcel" => Kind::Scel,
        "bcd" | "bdict" => Kind::Bcd,
        "yaml" | "yml" => Kind::Rime,
        _ => Kind::Text,
    }
}

fn read(path: &Path) -> Result<Vec<u8>, ConvertError> {
    Ok(std::fs::read(path)?)
}

/// 文本解码：UTF-8（含 BOM）、UTF-16（BOM）、否则按 GBK（搜狗导出的文本常是 GBK）。
fn decode(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return encoding_rs::UTF_16LE.decode(rest).0.into_owned();
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return encoding_rs::UTF_16BE.decode(rest).0.into_owned();
    }
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) => encoding_rs::GBK.decode(bytes).0.into_owned(),
    }
}

fn stem(path: &Path) -> String {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("导入词库")
        .to_owned()
}

/// 查拼音用的词库：词 → 读音（同一词取词频最高的那一条）。
fn load_lookup(path: &Path) -> Result<HashMap<String, String>, ConvertError> {
    let dictionary = Dictionary::from_path(path)?;
    let mut map: HashMap<String, (String, u32)> = HashMap::new();
    for entry in dictionary.entries() {
        match map.get_mut(entry.text) {
            Some((pinyin, frequency)) if entry.frequency >= *frequency => {
                *pinyin = entry.pinyin.to_owned();
                *frequency = entry.frequency;
            }
            Some(_) => {}
            None => {
                map.insert(
                    entry.text.to_owned(),
                    (entry.pinyin.to_owned(), entry.frequency),
                );
            }
        }
    }
    Ok(map
        .into_iter()
        .map(|(text, (pinyin, _))| (text, pinyin))
        .collect())
}

/// `.qj`：交给词库读取器，元数据里的名字一起带出来。
fn from_qj(path: &Path) -> Result<(Option<String>, Vec<Entry>, usize), ConvertError> {
    let dictionary = Dictionary::from_path(path)?;
    let name = dictionary
        .metadata()
        .map(|metadata| metadata.name.clone())
        .filter(|name| !name.is_empty());
    let mut entries = Vec::new();
    let mut skipped = 0usize;
    for entry in dictionary.entries() {
        if !is_chinese(entry.text) {
            skipped += 1;
            continue;
        }
        entries.push(Entry {
            text: entry.text.to_owned(),
            pinyin: normalize(entry.pinyin),
            weight: entry.frequency.max(MIN_WEIGHT),
        });
    }
    Ok((name, entries, skipped))
}

/// 文本源（`.tsv` / `.txt` / Rime `.dict.yaml`）：每行「词 TAB 拼音 [TAB 权重]」。
fn from_text(
    text: &str,
    rime: bool,
    default_weight: u32,
    lookup: Option<&HashMap<String, String>>,
) -> (Option<String>, Vec<Entry>, usize) {
    let mut name = None;
    let mut entries = Vec::new();
    let mut skipped = 0usize;
    let mut started = !rime;
    for raw in text.lines() {
        let line = raw.trim();
        if rime && !started {
            if let Some(value) = line.strip_prefix("name:") {
                let value = value.trim().trim_matches('"');
                if !value.is_empty() {
                    name = Some(value.to_owned());
                }
            }
            if !line.contains('\t') {
                continue;
            }
            started = true;
        }
        if line.is_empty() || line.starts_with('#') || line == "---" || line == "..." {
            continue;
        }
        match parse_text_line(line, default_weight, lookup) {
            Some(entry) => entries.push(entry),
            None => skipped += 1,
        }
    }
    (name, entries, skipped)
}

/// 一行文本 → 词目；没有词、没有拼音（又查不到）、不是中文都返回 `None`。
fn parse_text_line(
    line: &str,
    default_weight: u32,
    lookup: Option<&HashMap<String, String>>,
) -> Option<Entry> {
    let fields: Vec<&str> = line.split('\t').map(str::trim).collect();
    let (word, rest) = if fields.len() >= 2 {
        (fields[0], Some(fields[1..].to_vec()))
    } else {
        // 没有制表符：按空白拆，倒数第二个数字当权重、前面的当拼音（`开发 kai fa 9000`）。
        let mut tokens = line.split_whitespace();
        let word = tokens.next()?;
        let rest: Vec<&str> = tokens.collect();
        (word, if rest.is_empty() { None } else { Some(rest) })
    };
    if word.is_empty() || !is_chinese(word) {
        return None;
    }
    let rest = rest?;
    let mut weight = default_weight;
    let mut reading: Vec<&str> = rest;
    while let Some(last) = reading.last() {
        match last.parse::<u32>() {
            Ok(value) => {
                weight = value;
                reading.pop();
            }
            Err(_) => break,
        }
    }
    // 两列且第 2 列是数字：那是权重，没有拼音。
    let pinyin = if reading.is_empty() {
        lookup?.get(word)?.clone()
    } else {
        reading.join(" ")
    };
    let pinyin = normalize(&pinyin);
    if pinyin.is_empty() {
        return None;
    }
    Some(Entry {
        text: word.to_owned(),
        pinyin,
        weight: weight.max(MIN_WEIGHT),
    })
}

/// 搜狗细胞词库：0x1540 起是拼音表，0x2628 起是码表。
fn from_scel(
    data: &[u8],
    default_weight: u32,
) -> Result<(Option<String>, Vec<Entry>, usize), ConvertError> {
    let name = utf16(data, 0x130, 0x338usize.saturating_sub(0x130)).filter(|name| !name.is_empty());
    if data.len() < 0x2628 {
        return Err(corrupt("不是搜狗 .scel 文件（长度不够）"));
    }
    let words = u32::from_le_bytes([data[0x120], data[0x121], data[0x122], data[0x123]]) as usize;
    let mut pinyin_table: Vec<String> = Vec::new();
    let mut pos = 0x1540;
    if let Some(length) = u16_at(data, pos) {
        pos += 4;
        pinyin_table.reserve(length as usize);
        for _ in 0..length as usize {
            let Some(id) = u16_at(data, pos) else { break };
            let Some(bytes) = u16_at(data, pos + 2) else {
                break;
            };
            pos += 4;
            let value = utf16(data, pos, bytes as usize).unwrap_or_default();
            pos = pos.saturating_add(bytes as usize);
            if id as usize >= pinyin_table.len() {
                pinyin_table.resize(id as usize + 1, String::new());
            }
            pinyin_table[id as usize] = value;
        }
    }
    if pinyin_table.is_empty() {
        return Err(corrupt("搜狗 .scel 的拼音表读不出来"));
    }
    let mut pos = 0x2628;
    let mut entries = Vec::new();
    let mut skipped = 0usize;
    for _ in 0..words {
        let Some(repeat) = u16_at(data, pos) else {
            break;
        };
        let Some(code_bytes) = u16_at(data, pos + 2) else {
            break;
        };
        pos += 4;
        let mut pinyin = String::new();
        for _ in 0..code_bytes as usize / 2 {
            let Some(index) = u16_at(data, pos) else {
                break;
            };
            pos += 2;
            if index as usize >= pinyin_table.len() {
                let letter = index as usize - pinyin_table.len() + b'a' as usize;
                if let Some(character) = char::from_u32(letter as u32) {
                    pinyin.push(character);
                }
            } else {
                if !pinyin.is_empty() {
                    pinyin.push(' ');
                }
                pinyin.push_str(&pinyin_table[index as usize]);
            }
        }
        for _ in 0..repeat.max(1) {
            let Some(word_bytes) = u16_at(data, pos) else {
                break;
            };
            pos += 2;
            let word = utf16(data, pos, word_bytes as usize).unwrap_or_default();
            pos = pos.saturating_add(word_bytes as usize);
            let Some(ext_bytes) = u16_at(data, pos) else {
                break;
            };
            pos = pos.saturating_add(2 + ext_bytes as usize);
            if word.is_empty() || pinyin.is_empty() || !is_chinese(&word) {
                skipped += 1;
                continue;
            }
            entries.push(Entry {
                text: word,
                pinyin: normalize(&pinyin),
                weight: default_weight.max(MIN_WEIGHT),
            });
        }
    }
    Ok((name, entries, skipped))
}

/// 百度分类词库：0x350 起是码表，词频是 16 位数，拼音用声母 / 韵母索引。
fn from_bcd(data: &[u8]) -> Result<(Option<String>, Vec<Entry>, usize), ConvertError> {
    let name = utf16(data, 0x90, 0x40).filter(|name| !name.is_empty());
    if data.len() <= 0x350 {
        return Err(corrupt("不是百度 .bcd 文件（长度不够）"));
    }
    let mut pos = 0x350;
    let mut entries = Vec::new();
    let mut skipped = 0usize;
    while data.len().saturating_sub(pos) > 4 {
        let Some(code_len) = u16_at(data, pos) else {
            break;
        };
        let Some(frequency) = u16_at(data, pos + 2) else {
            break;
        };
        pos += 4;
        let Some(peek) = data.get(pos..pos + 2) else {
            break;
        };
        // 格式三：编码和词不等长，编码是整串 UTF-16。
        if peek == [0u8, 0u8] {
            let Some(word_bytes) = u16_at(data, pos + 2) else {
                break;
            };
            pos += 4;
            let pinyin = utf16(data, pos, code_len as usize * 2).unwrap_or_default();
            pos = pos.saturating_add(code_len as usize * 2);
            let word = utf16(data, pos, word_bytes as usize * 2).unwrap_or_default();
            pos = pos.saturating_add(word_bytes as usize * 2);
            if word.is_empty() || pinyin.is_empty() || !is_chinese(&word) {
                skipped += 1;
                continue;
            }
            let weight = u32::from(frequency).max(MIN_WEIGHT);
            entries.push(Entry {
                text: word,
                pinyin: normalize(&pinyin),
                weight,
            });
            continue;
        }
        // 纯英文词条：编码和词是同一串 ASCII。
        if peek[0] as usize >= BCD_INITIALS.len() && peek[0] != 0xFF {
            pos = pos.saturating_add(code_len as usize);
            skipped += 1;
            continue;
        }
        // 一般格式：每音节一对（声母索引、韵母索引），0xFF 表示英文字母。
        let mut pinyin = String::new();
        for _ in 0..code_len {
            let Some(pair) = data.get(pos..pos + 2) else {
                break;
            };
            pos += 2;
            let initial = pair[0] as usize;
            let final_ = pair[1] as usize;
            if initial == 0xFF {
                if !pinyin.is_empty() {
                    pinyin.push(' ');
                }
                if let Some(character) = char::from_u32(final_ as u32) {
                    pinyin.push(character);
                }
                continue;
            }
            let (Some(initial), Some(final_)) = (BCD_INITIALS.get(initial), BCD_FINALS.get(final_))
            else {
                pinyin.clear();
                break;
            };
            if !pinyin.is_empty() {
                pinyin.push(' ');
            }
            pinyin.push_str(initial);
            pinyin.push_str(final_);
        }
        let word = utf16(data, pos, code_len as usize * 2).unwrap_or_default();
        pos = pos.saturating_add(code_len as usize * 2);
        if word.is_empty() || pinyin.is_empty() || !is_chinese(&word) {
            skipped += 1;
            continue;
        }
        let weight = u32::from(frequency).max(MIN_WEIGHT);
        entries.push(Entry {
            text: word,
            pinyin: normalize(&pinyin),
            weight,
        });
    }
    Ok((name, entries, skipped))
}

/// 读 UTF-16LE 字符串，去掉结尾的 `\0`。
fn utf16(data: &[u8], start: usize, len: usize) -> Option<String> {
    let slice = data.get(start..start.checked_add(len)?)?;
    let units: Vec<u16> = slice
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .take_while(|unit| *unit != 0)
        .collect();
    Some(String::from_utf16_lossy(&units).trim().to_owned())
}

fn u16_at(data: &[u8], pos: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*data.get(pos)?, *data.get(pos + 1)?]))
}

/// 拼音规范化：小写、去声调数字、`ü → v`、`'` 当分隔符、压掉多余空白。
fn normalize(pinyin: &str) -> String {
    pinyin
        .replace(['ü', 'Ü'], "v")
        .replace('\'', " ")
        .split_whitespace()
        .map(|syllable| {
            syllable
                .trim_end_matches(|character: char| character.is_ascii_digit())
                .to_lowercase()
        })
        .filter(|syllable| !syllable.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// 词里含汉字就算中文。
fn is_chinese(text: &str) -> bool {
    text.chars().any(|character| {
        matches!(
            character,
            '\u{3400}'..='\u{4DBF}'
                | '\u{4E00}'..='\u{9FFF}'
                | '\u{F900}'..='\u{FAFF}'
                | '\u{20000}'..='\u{2FA1F}'
        )
    })
}

fn corrupt(reason: &str) -> ConvertError {
    ConvertError::Verify(reason.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_lines_take_tab_separated_rows() {
        let entry = parse_text_line("开发\tkai fa\t9000", 1000, None).unwrap();
        assert_eq!(entry.text, "开发");
        assert_eq!(entry.pinyin, "kai fa");
        assert_eq!(entry.weight, 9000);
    }

    #[test]
    fn text_lines_without_pinyin_use_the_lookup() {
        let mut lookup = HashMap::new();
        lookup.insert("开发".to_owned(), "kai fa".to_owned());
        let entry = parse_text_line("开发\t500", 1000, Some(&lookup)).unwrap();
        assert_eq!(entry.pinyin, "kai fa");
        assert_eq!(entry.weight, 500);
        assert!(parse_text_line("开发\t500", 1000, None).is_none());
    }

    #[test]
    fn text_lines_without_weight_get_the_default_and_the_floor() {
        let entry = parse_text_line("开发\tkai fa", 1000, None).unwrap();
        assert_eq!(entry.weight, 1000);
        let low = parse_text_line("开发\tkai fa\t3", 1000, None).unwrap();
        assert_eq!(low.weight, MIN_WEIGHT);
    }

    #[test]
    fn rime_tones_are_stripped() {
        assert_eq!(normalize("NI3'HAO3"), "ni hao");
        assert_eq!(normalize("lü4"), "lv");
    }

    #[test]
    fn yaml_header_gives_the_name_and_rows_are_parsed() {
        let text = "# Rime\n---\nname: law\nversion: \"1\"\n...\n合同法\the tong fa\t120\n";
        let (name, entries, skipped) = from_text(text, true, 1000, None);
        assert_eq!(name.as_deref(), Some("law"));
        assert_eq!(entries.len(), 1);
        assert_eq!(skipped, 0);
        assert_eq!(entries[0].pinyin, "he tong fa");
    }

    #[test]
    fn scel_round_trip_reads_a_minimal_file() {
        // 造一个最小 .scel：拼音表 1 项，1 个码（1 个拼音索引），1 个词。
        let mut data = vec![0u8; 0x2628];
        data[0x120..0x124].copy_from_slice(&1u32.to_le_bytes());
        data[0x1540..0x1542].copy_from_slice(&1u16.to_le_bytes());
        data[0x1544..0x1546].copy_from_slice(&0u16.to_le_bytes());
        data[0x1546..0x1548].copy_from_slice(&6u16.to_le_bytes());
        for (index, unit) in "kai".encode_utf16().enumerate() {
            let bytes = unit.to_le_bytes();
            let start = 0x1548 + index * 2;
            data[start] = bytes[0];
            data[start + 1] = bytes[1];
        }
        let mut pos = 0x2628;
        data.resize(pos + 14, 0);
        data[pos..pos + 2].copy_from_slice(&1u16.to_le_bytes()); // repeat
        data[pos + 2..pos + 4].copy_from_slice(&2u16.to_le_bytes()); // 拼音索引字节数
        data[pos + 4..pos + 6].copy_from_slice(&0u16.to_le_bytes()); // 拼音索引
        pos += 6;
        data[pos..pos + 2].copy_from_slice(&2u16.to_le_bytes()); // 词字节数
        let word = "开".encode_utf16().next().unwrap().to_le_bytes();
        data[pos + 2] = word[0];
        data[pos + 3] = word[1];
        data[pos + 4..pos + 6].copy_from_slice(&0u16.to_le_bytes()); // 描述信息
        let (_, entries, _) = from_scel(&data, 1000).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].text, "开");
        assert_eq!(entries[0].pinyin, "kai");
    }

    #[test]
    fn bcd_general_rows_use_the_index_tables() {
        // 「擦」：声母 0(c) + 韵母 27(a)，词频 7；权重抬到 100，避免进生僻组。
        let mut data = vec![0u8; 0x350];
        data.extend_from_slice(&1u16.to_le_bytes());
        data.extend_from_slice(&7u16.to_le_bytes());
        data.push(0);
        data.push(27);
        data.extend_from_slice(&"擦".encode_utf16().next().unwrap().to_le_bytes());
        let (_, entries, _) = from_bcd(&data).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].text, "擦");
        assert_eq!(entries[0].pinyin, "ca");
        assert_eq!(entries[0].weight, MIN_WEIGHT);
    }
}
