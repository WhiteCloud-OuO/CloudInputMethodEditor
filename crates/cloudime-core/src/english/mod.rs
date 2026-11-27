//! 英文模式（Caps Lock 亮着）的候选：敲的字母不当拼音，按英文词表给精确词与前缀补全。
//!
//! 这里的 [`suggest`] **不做拼错纠正**（`hallo` 不出 hello）：英文模式下往往是在打标识符或缩写。
//! 中文模式 + 中英混合输入的纠错在 `Engine::push_english` 里，按 `[input] english_correction` 三档走
//! [`Typos`] 与一处编辑；英文模式永远不纠错。

use std::collections::HashMap;

use cloudime_dictionary::WordList;

/// 英文拼写纠错的档位（`[input] english_correction`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EnglishCorrection {
    /// 关闭纠错（缺省）：只保留精确词与前缀补全。
    #[default]
    Off,

    /// 基本纠错：只在拼音不像话时查误拼表。
    Basic,

    /// 强化纠错：只要没有精确英文词就查误拼表，并允许一处编辑。
    Strong,
}

impl EnglishCorrection {
    /// 设置页 / 配置文件里的全部档位（顺序与单选按钮一致）。
    pub const ALL: [Self; 3] = [Self::Off, Self::Basic, Self::Strong];

    /// 配置里的写法（`off` / `basic` / `strong`）。
    pub fn key(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Basic => "basic",
            Self::Strong => "strong",
        }
    }
}

/// 英文误拼表：小写误拼 → 建议词。查询只做一次哈希查找，不执行 Lua。
#[derive(Debug, Default)]
pub struct Typos {
    by_typo: HashMap<String, Vec<String>>,
}

impl Typos {
    /// 解析 `误拼<TAB>建议词`（`#` 注释、空行忽略；两列都转小写）。
    pub fn parse(source: &str) -> Self {
        let mut by_typo: HashMap<String, Vec<String>> = HashMap::new();
        for raw in source.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut fields = line.split('\t');
            let Some(typo) = fields.next().map(str::trim).filter(|typo| !typo.is_empty()) else {
                continue;
            };
            let Some(suggestion) = fields
                .next()
                .map(str::trim)
                .filter(|suggestion| !suggestion.is_empty())
            else {
                continue;
            };
            let typo = typo.to_ascii_lowercase();
            let suggestion = suggestion.to_ascii_lowercase();
            if typo == suggestion
                || !typo.bytes().all(|byte| byte.is_ascii_alphabetic())
                || !suggestion.bytes().all(|byte| byte.is_ascii_alphabetic())
            {
                continue;
            }
            let list = by_typo.entry(typo).or_default();
            if list.len() >= 5 || list.contains(&suggestion) {
                continue;
            }
            list.push(suggestion);
        }
        Self { by_typo }
    }

    /// `typed`（已小写）对应的建议词；没有就是空。
    pub fn suggestions(&self, typed: &str) -> &[String] {
        self.by_typo.get(typed).map_or(&[], Vec::as_slice)
    }

    pub fn len(&self) -> usize {
        self.by_typo.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_typo.is_empty()
    }
}

/// 按敲的字母给英文候选：精确词（按词表里的大小写）第一，然后是前缀补全，
/// 补全按用户选过的次数、词频排序。大小写跟着敲的走：`Compa` 出 Company，`COMPA` 出 COMPANY。
///
/// `lists` 是若干词表，前面的优先（用户自己打过的词在前、随包词表在后）：精确词取第一个有的，补全合在一起排。
pub fn suggest(
    lists: &[&WordList],
    typed: &str,
    weight: impl Fn(&str) -> u32,
    limit: usize,
) -> Vec<String> {
    let code = typed.to_ascii_lowercase();
    if code.is_empty() || limit == 0 {
        return Vec::new();
    }
    let mut result: Vec<String> = Vec::with_capacity(limit);
    if let Some(word) = lists.iter().find_map(|words| words.get(&code)) {
        result.push(adapt_case(word, typed));
    }
    let ranked = |mut hits: Vec<(&str, u32)>, result: &mut Vec<String>| {
        hits.sort_by(|a, b| {
            weight(b.0)
                .cmp(&weight(a.0))
                .then_with(|| b.1.cmp(&a.1))
                .then_with(|| a.0.cmp(b.0))
        });
        for (word, _) in hits {
            if result.len() >= limit {
                break;
            }
            let word = adapt_case(word, typed);
            if !result.contains(&word) {
                result.push(word);
            }
        }
    };
    let completions: Vec<(&str, u32)> = lists
        .iter()
        .flat_map(|words| words.entries())
        .filter(|(entry_code, _, _)| entry_code.len() > code.len() && entry_code.starts_with(&code))
        .map(|(_, word, frequency)| (word, frequency))
        .collect();
    ranked(completions, &mut result);
    result
}

/// 词表里的写法按敲的大小写调整：全大写就全大写，首字母大写就首字母大写，其余照词表（iPhone 仍是 iPhone）。
fn adapt_case(word: &str, typed: &str) -> String {
    let mut chars = typed.chars();
    let first_upper = chars.next().is_some_and(|c| c.is_ascii_uppercase());
    let rest_upper = typed.len() >= 2 && typed.chars().all(|c| !c.is_ascii_lowercase());
    if first_upper && rest_upper {
        word.to_ascii_uppercase()
    } else if first_upper {
        let mut out = String::with_capacity(word.len());
        let mut word_chars = word.chars();
        if let Some(c) = word_chars.next() {
            out.extend(c.to_uppercase());
        }
        out.push_str(word_chars.as_str());
        out
    } else {
        word.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words() -> WordList {
        WordList::parse(
            "company\tcompany\t900\ncompare\tcompare\t500\ncompass\tcompass\t300\ncomma\tcomma\t100\n\
             iPhone\tiphone\t800\nhello\thello\t1000\nhollow\thollow\t200\nhelp\thelp\t700\n",
        )
        .unwrap()
    }

    #[test]
    fn exact_then_completions_only() {
        let list = words();
        assert_eq!(
            suggest(&[&list], "comp", |_| 0, 9),
            ["company", "compare", "compass"]
        );
        // 精确词第一，词表写法优先
        assert_eq!(suggest(&[&list], "iphone", |_| 0, 9), ["iPhone"]);
        // 不做拼错纠正：`helo` 只补全以它开头的词，`hello` / `help` 不冒出来
        assert!(suggest(&[&list], "helo", |_| 0, 9).is_empty());
        assert!(suggest(&[&list], "hlo", |_| 0, 9).is_empty());
        assert!(suggest(&[&list], "", |_| 0, 9).is_empty());
    }

    #[test]
    fn user_choices_and_limit_shape_the_order() {
        let list = words();
        let weight = |t: &str| u32::from(t == "compass");
        assert_eq!(suggest(&[&list], "comp", weight, 2), ["compass", "company"]);
    }

    #[test]
    fn case_follows_the_typed_letters() {
        let list = words();
        assert_eq!(suggest(&[&list], "Comp", |_| 0, 1), ["Company"]);
        assert_eq!(suggest(&[&list], "COMP", |_| 0, 1), ["COMPANY"]);
        assert_eq!(suggest(&[&list], "Iphone", |_| 0, 1), ["IPhone"]);
        assert_eq!(adapt_case("hello", "H"), "Hello");
    }

    #[test]
    fn earlier_lists_win_for_exact_words_and_pool_for_completions() {
        let user = WordList::parse("gist\tgist\t3\n").unwrap();
        let main = WordList::parse("gist\tgist\t0\ngiant\tgiant\t900\ngift\tgift\t500\n").unwrap();
        // 用户表里的 gist 精确命中，补全从两张表合起来按词频排
        assert_eq!(
            suggest(&[&user, &main], "gi", |_| 0, 9),
            ["giant", "gift", "gist"]
        );
        // 精确命中就只出它（`gift` 差一处编辑，不纠错）
        assert_eq!(suggest(&[&user, &main], "gist", |_| 0, 9), ["gist"]);
        // `gis` 不是精确词，走补全：`gist` 以它开头
        assert_eq!(suggest(&[&main], "gis", |_| 0, 9), ["gist"]);
    }

    #[test]
    fn typos_parse_lowercase_and_deduplicate() {
        let typos = Typos::parse(
            "# 注释\nhelo\thello\nhelo\tHELLO\nhelo\thealth\na1\taccess\nrecieve\treceive\n",
        );
        assert_eq!(typos.suggestions("helo"), ["hello", "health"]);
        assert_eq!(typos.suggestions("recieve"), ["receive"]);
        assert!(typos.suggestions("nope").is_empty());
        assert_eq!(typos.len(), 2);
    }
}
