//! 仓颉连续输入自动组句：把一串编码按单字码切分，求最优覆盖路径。

use crate::shape::Table;

/// 一条自动组句候选。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CangjieSentence {
    /// 拼出来的文字。
    pub text: String,

    /// 每个字对应的单字码（按输入顺序）。
    pub syllables: Vec<String>,
}

struct Choice {
    prev: usize,
    text: String,
    syllable: String,
}

#[derive(Clone, Copy)]
struct Score {
    weight: i64,
    segments: usize,
}

impl Score {
    fn better_than(self, other: Score) -> bool {
        self.segments < other.segments
            || (self.segments == other.segments && self.weight > other.weight)
    }
}

impl Table {
    /// 把连续输入 `input` 切成若干单字码并拼成整句；切不完整返回空。
    ///
    /// 先按「段数更少」选路径，同段数比权重和；同一码有多个重码字时按码表顺序取第一个。
    pub fn cangjie_sentences(&self, input: &str) -> Vec<CangjieSentence> {
        self.cangjie_sentences_filtered(input, |_| true)
    }

    /// 同 [`Self::cangjie_sentences`]，但只使用 `keep(text)` 允许的单字（扩展区关闭时只留基本区）。
    ///
    /// 速成仓颉的 `input` 里可以带 `'` 分隔符：每一段单独切分后再拼起来，分隔符不会跨段。
    pub(crate) fn cangjie_sentences_filtered(
        &self,
        input: &str,
        keep: impl Fn(&str) -> bool,
    ) -> Vec<CangjieSentence> {
        if input.is_empty() {
            return Vec::new();
        }
        if self.cangjie_quick() {
            if !input.chars().all(|c| c.is_ascii_lowercase() || c == '\'') {
                return Vec::new();
            }
            let mut text = String::new();
            let mut syllables = Vec::new();
            let mut any = false;
            for segment in input.split('\'') {
                if segment.is_empty() {
                    continue;
                }
                any = true;
                let Some(part) = self.sentence_segment(segment, &keep) else {
                    return Vec::new();
                };
                text.push_str(&part.text);
                syllables.extend(part.syllables);
            }
            return any
                .then_some(CangjieSentence { text, syllables })
                .into_iter()
                .collect();
        }
        if !input.bytes().all(|byte| byte.is_ascii_lowercase()) {
            return Vec::new();
        }
        self.sentence_segment(input, &keep).into_iter().collect()
    }

    /// 把一段不含分隔符的编码按单字码切成最优路径。
    fn sentence_segment(
        &self,
        input: &str,
        keep: &impl Fn(&str) -> bool,
    ) -> Option<CangjieSentence> {
        let length = input.len();
        let max_code = self.max_code_length().min(length).max(1);
        let mut scores: Vec<Option<Score>> = vec![None; length + 1];
        let mut choices: Vec<Option<Choice>> = (0..=length).map(|_| None).collect();
        scores[0] = Some(Score {
            weight: 0,
            segments: 0,
        });
        for position in 0..length {
            let Some(previous) = scores[position] else {
                continue;
            };
            let remaining = length - position;
            for code_length in 1..=max_code.min(remaining) {
                let end = position + code_length;
                let code = &input[position..end];
                let Some(entry) = self
                    .exact(code)
                    .iter()
                    .find(|entry| entry.text.chars().count() == 1 && keep(&entry.text))
                else {
                    continue;
                };
                let score = Score {
                    weight: previous.weight + i64::from(entry.weight),
                    segments: previous.segments + 1,
                };
                if scores[end].is_none_or(|current| score.better_than(current)) {
                    scores[end] = Some(score);
                    choices[end] = Some(Choice {
                        prev: position,
                        text: entry.text.to_string(),
                        syllable: code.to_owned(),
                    });
                }
            }
        }
        scores[length]?;
        let mut parts = Vec::new();
        let mut position = length;
        while position > 0 {
            let choice = choices[position].take()?;
            parts.push((choice.text, choice.syllable));
            position = choice.prev;
        }
        parts.reverse();
        let text = parts.iter().map(|(text, _)| text.as_str()).collect();
        let syllables = parts.into_iter().map(|(_, syllable)| syllable).collect();
        Some(CangjieSentence { text, syllables })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shape::{CodeAlphabet, TableOptions};

    const TABLE: &str = "\
a\t日\t1
b\t月\t1
aa\t昌\t1
ab\t明\t1
bc\t山\t1
";

    fn table() -> Table {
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
        Table::parse_with_options(TABLE, 5, options).0
    }

    #[test]
    fn splits_long_input_into_characters() {
        let table = table();
        let sentences = table.cangjie_sentences("abab");
        assert_eq!(sentences.len(), 1);
        assert_eq!(sentences[0].text, "明明");
        assert_eq!(sentences[0].syllables, ["ab", "ab"]);
    }

    #[test]
    fn no_complete_cover_returns_empty() {
        assert!(table().cangjie_sentences("cc").is_empty());
    }
}
