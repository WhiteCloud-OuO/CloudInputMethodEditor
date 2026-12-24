//! 候选词数据模型。

mod correction;
mod kind;
mod layout;
mod list;

use serde::{Deserialize, Serialize};

pub use correction::SyllableCorrectionMark;
pub use kind::CandidateKind;
pub use layout::{CandidateLayout, GRID_ROWS, Grid, MAX_CELL_EMS};
pub use list::CandidateList;

/// 一个可上屏的候选。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Candidate {
    /// 上屏文本。
    pub text: String,

    /// 候选里显示的内容；为空时显示 [`Self::text`]，上屏始终用 `text`。
    #[serde(default)]
    pub display: Option<String>,

    /// 来源类型。
    pub kind: CandidateKind,

    /// 该候选对应的拼音音节，供平台层高亮已匹配部分。
    pub syllables: Vec<String>,

    /// 候选的辅助读音 / 标注；中文词库候选不使用。
    pub reading: Option<String>,

    /// 音节纠错标注：哪些字是按正确读音纠正来的，以及正确读音。
    /// 候选窗口把纠正的字与读音染成翻译 Tip 的未学习色，读音用翻译字体。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub syllable_correction: Option<Vec<SyllableCorrectionMark>>,

    /// 候选右侧要显示的**辅助码**（`XH` 这样；没有为 `None`，画不画由平台层看设置决定）。
    /// 作用域里**光标前那个音节**对应候选的那个字的码：`ai|qg` 显示「爱」的码、`aiqg|` 显示「情」的码。
    /// 只有双键拼音开着辅助码、而且挂着辅助码表时才填（见 `Engine::query_shuangpin`）。
    #[serde(default)]
    pub auxiliary: Option<String>,

    /// 上面那条码里**已经敲上**的前几位（`XH` 敲了 `X` 时是 `X`；一位都没敲就是 `None`）：
    /// 候选窗口把那几位画下划线，表示辅助码已经打上去了（见 `docs/design/input-schemes.md` §4）。
    #[serde(default)]
    pub auxiliary_typed: Option<String>,
}

impl Candidate {
    /// 候选里真正显示的内容：有 `display` 用它，否则用上屏文本。
    pub fn display_text(&self) -> &str {
        self.display.as_deref().unwrap_or(&self.text)
    }

    /// 把 `display` 拆成正文与尾部提示：`display` 是「正文 + 空格 + `reading`」时，尾部提示单独按角标样式画。
    /// 普通候选（含 `reading` 标注但没有拼进 `display` 的中文候选）返回整段与 `None`。
    pub fn display_and_hint(&self) -> (&str, Option<&str>) {
        if let Some(display) = self.display.as_deref()
            && let Some(reading) = self
                .reading
                .as_deref()
                .filter(|reading| !reading.is_empty())
            && let Some(main) = display.strip_suffix(reading)
            && let Some(main) = main.strip_suffix(' ')
        {
            return (main, Some(reading));
        }
        (self.display_text(), None)
    }
}

#[cfg(test)]
mod tests {
    use super::{Candidate, CandidateKind};

    fn candidate(text: &str, display: Option<&str>, reading: Option<&str>) -> Candidate {
        Candidate {
            text: text.to_owned(),
            display: display.map(str::to_owned),
            kind: CandidateKind::Shortcut,
            syllables: Vec::new(),
            reading: reading.map(str::to_owned),
            syllable_correction: None,
            auxiliary: None,
            auxiliary_typed: None,
        }
    }

    #[test]
    fn display_hint_splits_only_when_reading_is_appended() {
        let hinted = candidate("林", Some("林 lin"), Some("lin"));
        assert_eq!(hinted.display_and_hint(), ("林", Some("lin")));
        let plain = candidate("林", None, Some("lin"));
        assert_eq!(plain.display_and_hint(), ("林", None));
        let custom = candidate("云", Some("云 U+4E91"), None);
        assert_eq!(custom.display_and_hint(), ("云 U+4E91", None));
    }
}
