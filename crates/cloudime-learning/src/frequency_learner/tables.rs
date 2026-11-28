//! 各张表的路径、加载、保存与重建：用户词、按输入串的选择、个人英文词、个人敲错表、个人 n-gram。

use super::*;

impl FrequencyLearner {
    /// 个人英文词表文件与词频文件同目录。
    pub(super) fn english_path(frequency_path: &Path) -> PathBuf {
        frequency_path.with_file_name(USER_ENGLISH_FILE)
    }

    /// 从 `词\t次数` 读个人英文词，返回跳过的坏行数。
    pub(super) fn load_english(&mut self, source: &str) -> usize {
        let mut skipped = 0;
        for line in data_lines(source) {
            let Some((word, count)) = line
                .split_once('\t')
                .and_then(|(word, count)| Some((word, count.trim().parse::<u32>().ok()?)))
            else {
                skipped += 1;
                continue;
            };
            if count > 0 {
                self.english
                    .insert(word.to_ascii_lowercase(), (word.to_owned(), count));
            }
        }
        self.rebuild_english();
        skipped
    }

    /// 自造词库变了：中文用户词库与个人英文词表两张小表都重建（哪张用得上就哪张变）。
    pub(super) fn rebuild_bank(&mut self) {
        self.rebuild_words();
        self.rebuild_english();
    }

    /// 个人英文词很少，每次变化整个重建词表即可。次数当词频，补全时常用的在前。
    /// 自造词库里的英文词（Ctrl + 回车 收录）也并进来，词频取它的权重。
    pub(super) fn rebuild_english(&mut self) {
        let bank_english = self
            .bank
            .values()
            .any(|word| word.language == WordLanguage::English);
        if self.english.is_empty() && !bank_english {
            self.english_list = None;
            return;
        }
        let mut tsv: String = self
            .english
            .iter()
            .map(|(code, (word, count))| format!("{word}\t{code}\t{count}\n"))
            .collect();
        for (text, word) in &self.bank {
            if word.language != WordLanguage::English {
                continue;
            }
            let frequency = word.weight().round().clamp(1.0, f64::from(u32::MAX)) as u32;
            tsv.push_str(&format!(
                "{text}\t{}\t{frequency}\n",
                text.to_ascii_lowercase()
            ));
        }
        match WordList::parse(&tsv) {
            Ok(list) => self.english_list = Some(list),
            Err(error) => tracing::warn!(%error, "个人英文词表重建失败"),
        }
    }

    /// 个人英文词条数。
    pub fn english_count(&self) -> usize {
        self.english.len()
    }

    pub(super) fn save_english_to(&mut self, path: &Path) -> Result<(), LearningError> {
        let mut rows: Vec<&(String, u32)> = self.english.values().collect();
        rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        write_atomic(path, |file| {
            writeln!(file, "# 云朵个人英文词：词\\t次数")?;
            for (word, count) in rows {
                writeln!(file, "{word}\t{count}")?;
            }
            Ok(())
        })?;
        self.english_dirty = false;
        Ok(())
    }

    /// 按输入串记的选择文件与词频文件同目录。
    pub(super) fn choices_path(frequency_path: &Path) -> PathBuf {
        frequency_path.with_file_name(USER_CHOICES_FILE)
    }

    /// 从 `输入串\t词\t次数` 读按输入串记的选择，返回跳过的坏行数。
    pub(super) fn load_choices(&mut self, source: &str) -> usize {
        let mut skipped = 0;
        for line in data_lines(source) {
            let Some((input, text, count)) = parse_counted_pair(line) else {
                skipped += 1;
                continue;
            };
            if count > 0 {
                self.choices
                    .entry(input.to_owned())
                    .or_default()
                    .insert(text.to_owned(), count);
            }
        }
        skipped
    }

    pub(super) fn save_choices_to(&mut self, path: &Path) -> Result<(), LearningError> {
        let mut rows: Vec<(&String, &String, &u32)> = self
            .choices
            .iter()
            .flat_map(|(input, texts)| texts.iter().map(move |(text, count)| (input, text, count)))
            .collect();
        rows.sort_by(|a, b| {
            a.0.cmp(b.0)
                .then_with(|| b.2.cmp(a.2))
                .then_with(|| a.1.cmp(b.1))
        });
        write_atomic(path, |file| {
            writeln!(file, "# 云朵输入法按输入串记的选择：输入串\t词\t次数")?;
            for (input, text, count) in rows {
                writeln!(file, "{input}\t{text}\t{count}")?;
            }
            Ok(())
        })?;
        self.choices_dirty = false;
        Ok(())
    }

    /// 个人敲错表与词频文件同目录。
    pub(super) fn typos_path(frequency_path: &Path) -> PathBuf {
        frequency_path.with_file_name(USER_TYPOS_FILE)
    }

    /// 从 `敲的\t要的\t次数` 读个人敲错表，返回跳过的坏行数。
    pub(super) fn load_typos(&mut self, source: &str) -> usize {
        let mut skipped = 0;
        for line in data_lines(source) {
            let Some((typed, intended, count)) = parse_counted_pair(line) else {
                skipped += 1;
                continue;
            };
            if count > 0 {
                self.typos
                    .entry(typed.to_owned())
                    .or_default()
                    .insert(intended.to_owned(), count);
            }
        }
        skipped
    }

    pub(super) fn save_typos_to(&mut self, path: &Path) -> Result<(), LearningError> {
        let mut rows: Vec<(&String, &String, &u32)> = self
            .typos
            .iter()
            .flat_map(|(typed, intended)| {
                intended
                    .iter()
                    .map(move |(syllable, count)| (typed, syllable, count))
            })
            .collect();
        rows.sort_by(|a, b| {
            a.0.cmp(b.0)
                .then_with(|| b.2.cmp(a.2))
                .then_with(|| a.1.cmp(b.1))
        });
        write_atomic(path, |file| {
            writeln!(file, "# 云朵个人敲错表：敲的\t要的\t次数")?;
            for (typed, intended, count) in rows {
                writeln!(file, "{typed}\t{intended}\t{count}")?;
            }
            Ok(())
        })?;
        self.typos_dirty = false;
        Ok(())
    }

    /// 个人敲错表条数。
    pub fn typo_count_total(&self) -> usize {
        self.typos.values().map(HashMap::len).sum()
    }

    /// 按输入串记的选择条数。
    pub fn choice_count(&self) -> usize {
        self.choices.values().map(HashMap::len).sum()
    }

    /// 所有按输入串记的计数减半，去掉减到零的。
    pub(super) fn decay_choices(&mut self) {
        for texts in self.choices.values_mut() {
            texts.retain(|_, count| {
                *count /= 2;
                *count > 0
            });
        }
        self.choices.retain(|_, texts| !texts.is_empty());
    }

    /// 用户词文件与词频文件同目录。
    pub(super) fn words_path(frequency_path: &Path) -> PathBuf {
        frequency_path.with_file_name(USER_WORDS_FILE)
    }

    /// 形码用户词文件与词频文件同目录。
    pub(super) fn shape_words_path(frequency_path: &Path) -> PathBuf {
        frequency_path.with_file_name(USER_SHAPE_WORDS_FILE)
    }

    /// 写形码用户词。
    pub(super) fn save_shape_words_to(&mut self, path: &Path) -> Result<(), LearningError> {
        write_atomic(path, |file| {
            writeln!(file, "# 云朵形码用户词：编码\t文字\t权重")?;
            for (code, text, weight) in self.shape_words.entries() {
                writeln!(file, "{code}\t{text}\t{weight}")?;
            }
            Ok(())
        })?;
        self.shape_dirty = false;
        Ok(())
    }

    /// 个人 n-gram 文件与词频文件同目录。
    pub(super) fn ngram_path(frequency_path: &Path) -> PathBuf {
        frequency_path.with_file_name(USER_NGRAM_FILE)
    }

    /// 个人 n-gram 里不同的转移条数（二元对 + 三元条）。
    pub fn ngram_transition_count(&self) -> usize {
        self.ngram.transition_count()
    }

    pub(super) fn save_ngram_to(&mut self, path: &Path) -> Result<(), LearningError> {
        let tsv = self.ngram.to_tsv();
        write_atomic(path, |file| {
            writeln!(file, "# 云朵个人 n-gram：前词\t后词\t次数，句首用 <s>")?;
            file.write_all(tsv.as_bytes())
        })?;
        self.ngram_dirty = false;
        Ok(())
    }

    /// 从主词库同款 TSV 读用户词，返回跳过的坏行数。
    pub(super) fn load_words(&mut self, source: &str) -> usize {
        let mut skipped = 0;
        for line in data_lines(source) {
            let mut fields = line.split('\t');
            let (Some(text), Some(pinyin)) = (fields.next(), fields.next()) else {
                skipped += 1;
                continue;
            };
            if text.is_empty() || pinyin.trim().is_empty() {
                skipped += 1;
                continue;
            }
            self.words.insert(text.to_owned(), pinyin.trim().to_owned());
        }
        self.rebuild_words();
        skipped
    }

    /// 用户词与自造词很少，每次变化整个重建小词库即可。自造词的词频就是它的用户权重（`bank` 里的 `weight`）。
    pub(super) fn rebuild_words(&mut self) {
        if self.words.is_empty() && self.bank.is_empty() {
            self.user_dictionary = None;
            return;
        }
        let mut tsv = String::new();
        for (text, pinyin) in &self.words {
            if self.bank.contains_key(text) {
                continue;
            }
            tsv.push_str(&format!("{text}\t{pinyin}\t{USER_WORD_FREQUENCY}\n"));
        }
        for (text, word) in &self.bank {
            if word.language != WordLanguage::Chinese {
                continue;
            }
            let frequency = word.weight().round().clamp(1.0, f64::from(u32::MAX)) as u32;
            tsv.push_str(&format!("{text}\t{}\t{frequency}\n", word.pinyin));
        }
        match Dictionary::parse(&tsv) {
            Ok(dictionary) => self.user_dictionary = Some(dictionary),
            Err(error) => tracing::warn!(%error, "用户词库重建失败"),
        }
    }

    /// 用户词（含自造词）条数。
    pub fn word_count(&self) -> usize {
        self.words.len() + self.bank.len()
    }

    /// 自造词库的缺省路径（与词频文件同目录）；显式路径见 `from_path_with_user_word_bank`。
    pub(super) fn bank_path(frequency_path: &Path) -> PathBuf {
        frequency_path.with_file_name(user_word_bank::DEFAULT_FILE)
    }

    /// 自造词库条数。
    pub fn bank_count(&self) -> usize {
        self.bank.len()
    }

    pub(super) fn save_bank_to(&mut self, path: &Path) -> Result<(), LearningError> {
        user_word_bank::save(path, &self.bank)?;
        self.bank_dirty = false;
        Ok(())
    }

    pub(super) fn save_words_to(&mut self, path: &Path) -> Result<(), LearningError> {
        write_atomic(path, |file| {
            writeln!(file, "# 云朵用户词：词\\t拼音\\t词频，与主词库同格式")?;
            for (text, pinyin) in &self.words {
                writeln!(file, "{text}\t{pinyin}\t{USER_WORD_FREQUENCY}")?;
            }
            Ok(())
        })?;
        self.words_dirty = false;
        Ok(())
    }
}
