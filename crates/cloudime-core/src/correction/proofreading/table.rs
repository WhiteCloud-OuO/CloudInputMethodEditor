//! 中文音节纠错表：词、正确读音、常见错误读音，按错误读音索引。

use std::collections::HashMap;

use super::SyllableCorrection;

/// 从 `中文音节纠错.tsv` 读出来的整张表。
#[derive(Debug, Clone, Default)]
pub struct SyllableCorrections {
    rules: Vec<SyllableCorrection>,

    /// 错误读音（音节直接拼起来，不含分隔符）→ 规则下标。
    by_wrong: HashMap<String, Vec<usize>>,
}

impl SyllableCorrections {
    /// 解析 TSV：`词\t正确读音\t错误读音`，读音用空格分隔。
    ///
    /// 跳过空行、注释和字数与音节数对不上的行（数据由人工维护，坏一行不能影响整个文件）。
    pub fn parse(tsv: &str) -> Self {
        let mut rules = Vec::new();
        let mut by_wrong: HashMap<String, Vec<usize>> = HashMap::new();
        let mut skipped = 0usize;
        for line in tsv.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut parts = line.split('\t');
            let (Some(word), Some(correct), Some(wrong)) =
                (parts.next(), parts.next(), parts.next())
            else {
                skipped += 1;
                continue;
            };
            if parts.next().is_some() {
                skipped += 1;
                continue;
            }
            let word = word.trim();
            let correct: Vec<String> = correct.split_whitespace().map(str::to_owned).collect();
            let wrong: Vec<String> = wrong.split_whitespace().map(str::to_owned).collect();
            if word.is_empty()
                || correct.is_empty()
                || correct.len() != wrong.len()
                || word.chars().count() != correct.len()
                || correct == wrong
            {
                skipped += 1;
                continue;
            }
            let index = rules.len();
            by_wrong.entry(wrong.concat()).or_default().push(index);
            rules.push(SyllableCorrection {
                word: word.to_owned(),
                correct,
                wrong,
            });
        }
        if skipped > 0 {
            tracing::warn!(skipped, "中文音节纠错表有无效行，已跳过");
        }
        Self { rules, by_wrong }
    }

    /// 有效规则条数。
    pub fn len(&self) -> usize {
        self.rules.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// 按错误读音找规则；`scope` 里的 `'` 分隔符会忽略。
    pub fn matches<'a>(
        &'a self,
        scope: &str,
    ) -> impl Iterator<Item = (usize, &'a SyllableCorrection)> + 'a {
        let key: String = scope.chars().filter(|c| *c != '\'').collect();
        self.by_wrong
            .get(&key)
            .into_iter()
            .flatten()
            .filter_map(move |&index| self.rules.get(index).map(|rule| (index, rule)))
    }

    /// 这次输入是否正好是这个词的错误读音。
    pub fn find(&self, scope: &str, word: &str) -> Option<(usize, &SyllableCorrection)> {
        self.matches(scope).find(|(_, rule)| rule.word == word)
    }

    pub fn get(&self, index: usize) -> Option<&SyllableCorrection> {
        self.rules.get(index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TSV: &str = "\
藤蔓\tteng wan\tteng man
恪守\tke shou\tge shou
苦学不辍\tbu chuo\tbu duo
参差\tcen ci\tcan cha
";

    #[test]
    fn parses_and_indexes_by_the_wrong_reading() {
        let table = SyllableCorrections::parse(TSV);
        assert_eq!(table.len(), 3, "字数与音节数对不上的行应跳过");
        let found: Vec<&str> = table
            .matches("tengman")
            .map(|(_, rule)| rule.word.as_str())
            .collect();
        assert_eq!(found, ["藤蔓"]);
        assert_eq!(table.matches("teng'man").count(), 1);
        assert_eq!(table.matches("tengwan").count(), 0);
        assert!(table.find("tengman", "藤蔓").is_some());
        assert!(table.find("tengman", "恪守").is_none());
    }

    #[test]
    fn differences_are_the_corrected_characters() {
        let table = SyllableCorrections::parse(TSV);
        let (_, rule) = table.find("geshou", "恪守").unwrap();
        assert_eq!(rule.differences().collect::<Vec<_>>(), [(0, "ke")]);
        let (_, rule) = table.find("cancha", "参差").unwrap();
        assert_eq!(
            rule.differences().collect::<Vec<_>>(),
            [(0, "cen"), (1, "ci")]
        );
    }

    #[test]
    fn the_shipped_table_parses() {
        let tsv = include_str!("../../../../../data/proofreading/中文音节纠错.tsv");
        let table = SyllableCorrections::parse(tsv);
        assert!(table.len() >= 200, "随包纠错表条数 {}", table.len());
        assert!(table.find("tengman", "藤蔓").is_some());
    }
}
