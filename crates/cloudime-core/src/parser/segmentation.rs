use std::fmt;

use cloudime_dictionary::{SyllablePattern, canonical_syllable};

/// 切分出的一个音节。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Syllable {
    /// 用户敲的字母。
    pub text: String,

    /// 是完整音节；否则是声母（简拼 `k`）或未打完的前缀（`zho`）。
    pub complete: bool,

    /// 双拼简拼的声母精确匹配（`text` 是完整声母，`z` 不匹配 `zh...`）。
    pub initial: bool,

    /// 双拼零声母简拼组：非空时只匹配这些完整音节。
    pub group: Vec<String>,

    /// 双拼辅助码（大写，贴在音节后显示；普通全拼为空）。
    pub auxiliary: String,
}

impl Syllable {
    pub fn complete(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            complete: true,
            initial: false,
            group: Vec::new(),
            auxiliary: String::new(),
        }
    }

    pub fn partial(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            complete: false,
            initial: false,
            group: Vec::new(),
            auxiliary: String::new(),
        }
    }

    /// 双拼简拼按方案声母精确匹配（`text` 是完整声母）。
    pub fn initial(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            complete: false,
            initial: true,
            group: Vec::new(),
            auxiliary: String::new(),
        }
    }

    /// 双拼零声母简拼：`text` 是显示 / 收窄用的公共前缀，`group` 是允许的完整音节。
    pub fn group(text: &str, group: Vec<String>) -> Self {
        Self {
            text: text.to_owned(),
            complete: false,
            initial: false,
            group,
            auxiliary: String::new(),
        }
    }

    pub fn pattern(&self) -> SyllablePattern<'_> {
        SyllablePattern {
            text: canonical_syllable(&self.text),
            complete: self.complete,
            initial: self.initial,
            group: &self.group,
        }
    }
}

/// 一种切分方式。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Segmentation {
    /// 音节，顺序与输入一致。
    pub syllables: Vec<Syllable>,
}

impl Segmentation {
    pub fn patterns(&self) -> Vec<SyllablePattern<'_>> {
        self.syllables.iter().map(Syllable::pattern).collect()
    }

    /// 覆盖的输入字母数（不含 `'`）。
    pub fn letters(&self) -> usize {
        self.syllables.iter().map(|s| s.text.len()).sum()
    }

    pub fn incomplete_count(&self) -> usize {
        self.syllables.iter().filter(|s| !s.complete).count()
    }

    pub fn last_is_partial(&self) -> bool {
        self.syllables.last().is_some_and(|s| !s.complete)
    }

    /// 用分隔符连接各音节，给 marked text 用：`kai'fa`、`k'f`。
    pub fn joined(&self, separator: &str) -> String {
        self.syllables
            .iter()
            .map(|s| s.text.as_str())
            .collect::<Vec<_>>()
            .join(separator)
    }
}

impl fmt::Display for Segmentation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, syllable) in self.syllables.iter().enumerate() {
            if i > 0 {
                f.write_str(" ")?;
            }
            f.write_str(&syllable.text)?;
            if !syllable.complete {
                f.write_str("…")?;
            }
        }
        Ok(())
    }
}
