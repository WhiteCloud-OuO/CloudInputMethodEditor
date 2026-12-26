use serde::{Deserialize, Serialize};

/// 更新渠道。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdateChannel {
    /// 只看正式版。
    #[default]
    Stable,

    /// 正式版、修复版与测试版（alpha / beta / preview / fixed / stable）里最新的那个。
    Beta,
}

impl UpdateChannel {
    /// 全部取值，设置界面按这个顺序列出。
    pub const ALL: [Self; 2] = [Self::Stable, Self::Beta];

    /// 配置文件里的写法。
    pub fn key(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Beta => "beta",
        }
    }

    /// 界面上的名字。
    pub fn label(self) -> &'static str {
        match self {
            Self::Stable => "正式版",
            Self::Beta => "测试版",
        }
    }

    /// 索引里标着 `release_channel` 的版本在这个渠道里看不看得到。
    ///
    /// `stable` 渠道看正式版与修复版（`stable` / `fixed`）；`beta` 渠道看全部渠道。
    pub fn includes(self, release_channel: &str) -> bool {
        match self {
            Self::Stable => matches!(release_channel, "stable" | "fixed"),
            Self::Beta => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::UpdateChannel;

    #[test]
    fn stable_sees_stable_and_fixed_but_not_test_channels() {
        assert!(UpdateChannel::Stable.includes("stable"));
        assert!(UpdateChannel::Stable.includes("fixed"));
        assert!(!UpdateChannel::Stable.includes("alpha"));
        assert!(!UpdateChannel::Stable.includes("beta"));
        assert!(!UpdateChannel::Stable.includes("preview"));
    }

    #[test]
    fn beta_sees_every_channel() {
        for channel in ["alpha", "beta", "stable", "fixed", "preview"] {
            assert!(UpdateChannel::Beta.includes(channel), "{channel}");
        }
    }
}
