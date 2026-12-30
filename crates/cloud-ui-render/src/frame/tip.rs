//! 候选窗口底部那一行左侧的翻译 Tip：一段一段画，词性斜体、释义常规。

use super::Tone;

/// 翻译 Tip 的一段文字。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TipSegment {
    /// 文本。
    pub text: String,

    /// 深浅：释义按词条学没学会（[`Tone::TranslateFresh`] / [`Tone::TranslateLearned`]），
    /// 词性与分隔符用 [`Tone::Faint`]。
    pub tone: Tone,

    /// 斜体（词性用）。
    pub italic: bool,

    /// 画成角标（序号字体 + 角标色，如云输入候选的「云」/「☁️」）；`tone` / `italic` 不参与。
    pub badge: bool,
}

impl TipSegment {
    pub fn new(text: impl Into<String>, tone: Tone, italic: bool) -> Self {
        Self {
            text: text.into(),
            tone,
            italic,
            badge: false,
        }
    }

    /// 额外内容后面紧跟的一个角标（与候选右侧来源角标同一套字体 / 颜色）。
    pub fn badge(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            tone: Tone::Faint,
            italic: false,
            badge: true,
        }
    }
}
