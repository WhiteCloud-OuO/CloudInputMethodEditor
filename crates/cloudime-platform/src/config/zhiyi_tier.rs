//! 知意的运行档位：比几条候选、看多长的前文。只影响知意，换档不重载模型。

use cloudime_core::ChoiceTier;
use serde::{Deserialize, Serialize};

/// 设置里的流畅 / 均衡 / 精确三档。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ZhiyiTier {
    /// 只比前 5 条候选、看 32 字前文，最快也最省资源。
    Smooth,

    /// 前 9 条候选、64 字前文（缺省）。
    #[default]
    Balanced,

    /// 前 18 条候选、128 字前文（知意 `laya` 的全量窗口）。
    Precise,
}

impl ZhiyiTier {
    /// 设置界面的顺序。
    pub const ALL: [Self; 3] = [Self::Smooth, Self::Balanced, Self::Precise];

    /// 配置文件里的写法。
    pub fn key(self) -> &'static str {
        match self {
            Self::Smooth => "smooth",
            Self::Balanced => "balanced",
            Self::Precise => "precise",
        }
    }

    /// 界面上的名字。
    pub fn label(self) -> &'static str {
        match self {
            Self::Smooth => "流畅",
            Self::Balanced => "均衡",
            Self::Precise => "精确",
        }
    }

    /// 给 Core 的选词档位：候选窗与前文长度都在那里定义。
    pub fn choice_tier(self) -> ChoiceTier {
        match self {
            Self::Smooth => ChoiceTier::Saver,
            Self::Balanced => ChoiceTier::Balanced,
            Self::Precise => ChoiceTier::Accurate,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_to_balanced_and_lists_smooth_first() {
        assert_eq!(ZhiyiTier::default(), ZhiyiTier::Balanced);
        assert_eq!(
            ZhiyiTier::ALL,
            [ZhiyiTier::Smooth, ZhiyiTier::Balanced, ZhiyiTier::Precise]
        );
        assert_eq!(ZhiyiTier::Smooth.key(), "smooth");
        assert_eq!(ZhiyiTier::Balanced.key(), "balanced");
        assert_eq!(ZhiyiTier::Precise.key(), "precise");
        assert_eq!(ZhiyiTier::Smooth.label(), "流畅");
        assert_eq!(ZhiyiTier::Balanced.label(), "均衡");
        assert_eq!(ZhiyiTier::Precise.label(), "精确");
    }

    #[test]
    fn maps_to_core_windows_and_context() {
        assert_eq!(ZhiyiTier::Smooth.choice_tier().window(), 5);
        assert_eq!(ZhiyiTier::Smooth.choice_tier().context_chars(false), 32);
        assert_eq!(ZhiyiTier::Smooth.choice_tier().context_chars(true), 48);

        assert_eq!(ZhiyiTier::Balanced.choice_tier().window(), 9);
        assert_eq!(ZhiyiTier::Balanced.choice_tier().context_chars(false), 64);
        assert_eq!(ZhiyiTier::Balanced.choice_tier().context_chars(true), 96);

        assert_eq!(ZhiyiTier::Precise.choice_tier().window(), 18);
        assert_eq!(ZhiyiTier::Precise.choice_tier().context_chars(false), 128);
        assert_eq!(ZhiyiTier::Precise.choice_tier().context_chars(true), 192);
    }
}
