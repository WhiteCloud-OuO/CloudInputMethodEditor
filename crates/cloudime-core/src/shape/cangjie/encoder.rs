//! 仓颉自动造词：标准仓颉按 Rime Cangjie5 的公式编码，速成仓颉按每字首尾码拼接编码。

use std::sync::OnceLock;

use super::formula::{Formula, encode as encode_formula, parse};
use crate::shape::Table;

const TAIL_ANCHOR: char = '\'';
const MAX_PHRASE_LENGTH: usize = 10;
const ENCODE_LIMIT: usize = 32;
const DFS_ATTEMPT_LIMIT: usize = 8192;

fn rules() -> &'static [Formula] {
    static RULES: OnceLock<Vec<Formula>> = OnceLock::new();
    RULES.get_or_init(|| {
        [
            parse(2, 2, "AaAzBaBbBz"),
            parse(3, 3, "AaAzBaBzCz"),
            parse(4, MAX_PHRASE_LENGTH, "AaBzCaYzZz"),
        ]
        .into_iter()
        .flatten()
        .collect()
    })
}

impl Table {
    /// 读尾锚表：一行 `文字<TAB>尾锚码`，格式不对的行跳过并返回原因。
    pub fn load_cangjie_stem(&mut self, source: &str) -> Vec<String> {
        let data = self.cangjie.get_or_insert_with(Default::default);
        let mut problems = Vec::new();
        for (index, raw) in source.lines().enumerate() {
            let line = raw.trim().trim_start_matches('\u{feff}');
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut fields = line.split('\t');
            let Some(text) = fields.next().map(str::trim).filter(|text| !text.is_empty()) else {
                problems.push(format!("第 {} 行：没有文字，已跳过", index + 1));
                continue;
            };
            let Some(stem) = fields.next().map(str::trim).filter(|stem| !stem.is_empty()) else {
                problems.push(format!("第 {} 行：没有尾锚码，已跳过", index + 1));
                continue;
            };
            let mut chars = text.chars();
            let Some(ch) = chars.next() else {
                continue;
            };
            if chars.next().is_some() {
                problems.push(format!(
                    "第 {} 行：尾锚表的文字要正好一个字，已跳过",
                    index + 1
                ));
                continue;
            }
            if !stem
                .chars()
                .all(|c| c.is_ascii_lowercase() || c == TAIL_ANCHOR)
            {
                problems.push(format!(
                    "第 {} 行：尾锚码 `{stem}` 含非法字符，已跳过",
                    index + 1
                ));
                continue;
            }
            data.stems.insert(ch, stem.into());
        }
        problems
    }

    /// 给文字算造词码；标准仓颉按 Rime Cangjie5 公式，速成仓颉按每字速成码拼接。
    ///
    /// 多码字会给出所有能拼出的短语码（去重、最多 32 个）；标准模式排除 `x` / `z` 开头的单字码，
    /// 速成模式排除 `x` / `z` 开头的速成码，单码字后面会同时给出带 `'` 分隔与不带分隔两种写法。
    pub fn encode_cangjie_phrase(&self, text: &str) -> Vec<String> {
        if self.cangjie_quick() {
            self.encode_quick_phrase(text)
        } else {
            self.encode_cangjie5_phrase(text)
        }
    }

    fn encode_cangjie5_phrase(&self, text: &str) -> Vec<String> {
        let Some(data) = self.cangjie.as_ref() else {
            return Vec::new();
        };
        let chars: Vec<char> = text.chars().collect();
        if chars.is_empty() || chars.len() > MAX_PHRASE_LENGTH {
            return Vec::new();
        }
        if chars.len() == 1 {
            return data
                .codes
                .get(&chars[0])
                .into_iter()
                .flatten()
                .filter_map(|index| self.entries.get(*index as usize))
                .map(|entry| entry.code.to_string())
                .collect();
        }
        let mut results = Vec::new();
        let mut current = Vec::with_capacity(chars.len());
        let mut limits = Limits {
            remaining: ENCODE_LIMIT,
            attempts: DFS_ATTEMPT_LIMIT,
        };
        self.dfs_encode(data, &chars, 0, &mut current, &mut results, &mut limits);
        results
    }

    fn encode_quick_phrase(&self, text: &str) -> Vec<String> {
        let Some(data) = self.cangjie.as_ref() else {
            return Vec::new();
        };
        let chars: Vec<char> = text.chars().collect();
        if chars.is_empty() || chars.len() > MAX_PHRASE_LENGTH {
            return Vec::new();
        }
        if chars.len() == 1 {
            let mut codes: Vec<String> = data
                .codes
                .get(&chars[0])
                .into_iter()
                .flatten()
                .filter_map(|index| self.entries.get(*index as usize))
                .map(|entry| entry.code.to_string())
                .collect();
            codes.sort();
            codes.dedup();
            return codes;
        }
        let options: Vec<Vec<String>> = chars
            .iter()
            .map(|&ch| self.quick_char_codes(data, ch))
            .collect();
        if options.iter().any(Vec::is_empty) {
            return Vec::new();
        }
        let mut results = Vec::new();
        let mut current = Vec::with_capacity(chars.len());
        let mut limits = Limits {
            remaining: ENCODE_LIMIT,
            attempts: DFS_ATTEMPT_LIMIT,
        };
        self.dfs_quick_encode(&options, 0, &mut current, &mut results, &mut limits);
        results
    }

    fn quick_char_codes(&self, data: &super::CangjieData, ch: char) -> Vec<String> {
        let mut codes: Vec<String> = data
            .codes
            .get(&ch)
            .into_iter()
            .flatten()
            .filter_map(|index| self.entries.get(*index as usize))
            .map(|entry| entry.code.to_string())
            .filter(|code| !is_excluded(code))
            .collect();
        codes.sort();
        codes.dedup();
        codes
    }

    fn dfs_quick_encode(
        &self,
        options: &[Vec<String>],
        position: usize,
        current: &mut Vec<String>,
        results: &mut Vec<String>,
        limits: &mut Limits,
    ) {
        if limits.remaining == 0 || limits.attempts == 0 {
            return;
        }
        if position == options.len() {
            limits.attempts = limits.attempts.saturating_sub(1);
            let mut plain = String::new();
            let mut delimited = String::new();
            for (index, code) in current.iter().enumerate() {
                plain.push_str(code);
                delimited.push_str(code);
                if code.chars().count() == 1 && index + 1 < current.len() {
                    delimited.push('\'');
                }
            }
            let candidates = if plain == delimited {
                vec![plain]
            } else {
                vec![delimited, plain]
            };
            for encoded in candidates {
                if limits.remaining == 0 {
                    break;
                }
                if !results.contains(&encoded) {
                    results.push(encoded);
                    limits.remaining -= 1;
                }
            }
            return;
        }
        for code in &options[position] {
            if limits.remaining == 0 || limits.attempts == 0 {
                return;
            }
            current.push(code.clone());
            self.dfs_quick_encode(options, position + 1, current, results, limits);
            current.pop();
        }
    }

    fn dfs_encode(
        &self,
        data: &super::CangjieData,
        chars: &[char],
        position: usize,
        current: &mut Vec<String>,
        results: &mut Vec<String>,
        limits: &mut Limits,
    ) {
        if limits.remaining == 0 || limits.attempts == 0 {
            return;
        }
        if position == chars.len() {
            limits.attempts = limits.attempts.saturating_sub(1);
            if let Some(encoded) = encode_phrase(current, rules(), TAIL_ANCHOR)
                && !results.contains(&encoded)
            {
                results.push(encoded);
                limits.remaining -= 1;
            }
            return;
        }
        let ch = chars[position];
        let translations: Vec<String> = if let Some(stem) = data.stems.get(&ch) {
            vec![stem.to_string()]
        } else {
            data.codes
                .get(&ch)
                .into_iter()
                .flatten()
                .filter_map(|index| self.entries.get(*index as usize))
                .map(|entry| entry.code.to_string())
                .collect()
        };
        for translation in translations {
            if is_excluded(&translation) {
                continue;
            }
            current.push(translation);
            self.dfs_encode(data, chars, position + 1, current, results, limits);
            current.pop();
            if limits.remaining == 0 || limits.attempts == 0 {
                return;
            }
        }
    }
}

struct Limits {
    remaining: usize,
    attempts: usize,
}

fn encode_phrase(codes: &[String], rules: &[Formula], tail_anchor: char) -> Option<String> {
    rules
        .iter()
        .find_map(|rule| encode_formula(codes, rule, tail_anchor))
}

fn is_excluded(code: &str) -> bool {
    code.starts_with('x') || code.starts_with('z')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shape::{CodeAlphabet, TableOptions};

    const TABLE: &str = "\
abc\t日\t1
def\t月\t1
dgh\t月\t1
ghi\t山\t1
abgr\t周\t1
";

    fn cangjie() -> Table {
        let options = TableOptions {
            cangjie: true,
            cangjie_quick: false,
            cangjie_sentence: true,
            candidate_dedup: false,
            z_modes: false,
            wildcard: false,
            alphabet: CodeAlphabet::default(),
            ..TableOptions::default()
        };
        let (mut table, problems) = Table::parse_with_options(TABLE, 5, options);
        assert!(problems.is_empty(), "{problems:?}");
        let problems = table.load_cangjie_stem("周\tab'gr\n");
        assert!(problems.is_empty(), "{problems:?}");
        table
    }

    #[test]
    fn encodes_two_and_three_char_phrases() {
        let table = cangjie();
        assert_eq!(table.encode_cangjie_phrase("日月"), ["acdef", "acdgh"]);
        assert_eq!(table.encode_cangjie_phrase("日月山"), ["acdfi", "acdhi"]);
    }

    #[test]
    fn encodes_all_char_code_variants() {
        let table = cangjie();
        let codes = table.encode_cangjie_phrase("月山");
        assert_eq!(codes.len(), 2, "{codes:?}");
    }

    #[test]
    fn stem_controls_tail_code() {
        let table = cangjie();
        let codes = table.encode_cangjie_phrase("周月");
        assert_eq!(codes, ["abdef", "abdgh"]);
    }
}
