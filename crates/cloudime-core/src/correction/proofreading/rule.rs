//! 一条中文音节纠错：词、正确读音、常见错误读音。

/// 词 → 正确读音 / 错误读音；字数与音节数相同。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyllableCorrection {
    /// 正确的词。
    pub word: String,

    /// 每个字的正确读音（完整音节）。
    pub correct: Vec<String>,

    /// 用户可能敲成的错误读音；与 `correct` 等长，按位置对应。
    pub wrong: Vec<String>,
}

impl SyllableCorrection {
    /// 错误读音里与正确读音不同的音节：`(字下标, 正确读音)`。
    pub fn differences(&self) -> impl Iterator<Item = (usize, &str)> {
        self.correct
            .iter()
            .zip(&self.wrong)
            .enumerate()
            .filter(|(_, (correct, wrong))| correct != wrong)
            .map(|(index, (correct, _))| (index, correct.as_str()))
    }
}
