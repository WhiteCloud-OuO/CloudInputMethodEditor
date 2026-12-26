mod asset;
mod fetch;
mod release;
mod signature;

pub use asset::Asset;
pub(crate) use fetch::fetch_index;
pub use release::Release;
pub use signature::{PUBLIC_KEYS, verify};

use serde::Deserialize;

use cloudime_platform::UpdateChannel;

use crate::{Available, Target, UpdateError, Version};

/// 认得的索引格式版本；发版侧改了已有字段的含义才会加一，见到别的号就不读。
pub const SCHEMA_VERSION: u32 = 1;

/// 版本索引 `releases.json`，只取检查更新用得着的字段。
#[derive(Debug, Clone, Deserialize)]
pub struct Index {
    pub schema_version: u32,

    /// 从新到旧。
    pub releases: Vec<Release>,
}

impl Index {
    /// 解析已经验过签名的索引。
    pub fn parse(bytes: &[u8]) -> Result<Self, UpdateError> {
        let index: Self = serde_json::from_slice(bytes)?;
        if index.schema_version != SCHEMA_VERSION {
            return Err(UpdateError::UnsupportedSchema(index.schema_version));
        }
        Ok(index)
    }

    /// 比 `current` 新、渠道里看得到、有这台机器安装包的版本里最新的那个。
    pub fn newest(
        &self,
        current: &Version,
        target: Target,
        channel: UpdateChannel,
    ) -> Option<Available> {
        self.releases
            .iter()
            .filter(|release| channel.includes(&release.channel))
            .filter(|release| {
                release
                    .assets
                    .iter()
                    .any(|asset| asset.platform == target.platform && asset.cpu == target.cpu)
            })
            .filter_map(|release| Some((Version::parse(&release.version)?, release)))
            .filter(|(version, _)| version > current)
            .max_by(|(left, _), (right, _)| left.cmp(right))
            .map(|(_, release)| Available {
                version: release.version.clone(),
                channel: release.channel.clone(),
                date: release.date.clone(),
                notes: release.notes.clone(),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 另一架构的机器（安装包只有 x86_64，arm64 资产是别的机器的）。
    const ARM64: Target = Target {
        platform: "windows",
        cpu: "arm64",
    };
    const WINDOWS: Target = Target {
        platform: "windows",
        cpu: "x86_64",
    };

    fn index() -> Index {
        Index::parse(
            br#"{
              "schema_version": 1,
              "releases": [
                {"version": "0.0.6-preview.1", "channel": "preview", "assets": [{"platform": "windows", "cpu": "arm64"}]},
                {"version": "0.0.5-alpha.1", "channel": "alpha", "assets": [{"platform": "windows", "cpu": "x86_64"}]},
                {"version": "0.0.4-beta.1", "channel": "beta", "assets": [{"platform": "windows", "cpu": "arm64"}]},
                {"version": "0.0.2", "channel": "fixed", "date": "2026-10-01", "notes": ["a"],
                 "assets": [{"platform": "windows", "cpu": "arm64"}, {"platform": "windows", "cpu": "x86_64"}]},
                {"version": "0.0.1", "channel": "stable", "assets": [{"platform": "windows", "cpu": "arm64"}]}
              ]
            }"#,
        )
        .unwrap()
    }

    fn newest(current: &str, target: Target, channel: UpdateChannel) -> Option<String> {
        index()
            .newest(&Version::parse(current).unwrap(), target, channel)
            .map(|available| available.version)
    }

    #[test]
    fn stable_channel_takes_stable_and_fixed_but_skips_test_channels() {
        assert_eq!(
            newest("0.0.1", ARM64, UpdateChannel::Stable).as_deref(),
            Some("0.0.2"),
            "stable 渠道能收到 fixed 修复版"
        );
        assert_eq!(newest("0.0.2", ARM64, UpdateChannel::Stable), None);
        assert_eq!(
            newest("0.0.1", WINDOWS, UpdateChannel::Stable).as_deref(),
            Some("0.0.2"),
            "alpha / beta / preview 对 stable 渠道不可见"
        );
    }

    #[test]
    fn beta_channel_takes_every_channel() {
        assert_eq!(
            newest("0.0.1", ARM64, UpdateChannel::Beta).as_deref(),
            Some("0.0.6-preview.1"),
            "测试渠道也包含 preview"
        );
        assert_eq!(
            newest("0.0.4-beta.2", WINDOWS, UpdateChannel::Beta).as_deref(),
            Some("0.0.5-alpha.1"),
            "测试渠道包含 alpha"
        );
    }

    #[test]
    fn only_releases_with_a_package_for_this_machine_count() {
        // 0.0.6-preview.1 只发了 arm64 安装包，x86_64 机器看不到它
        assert_eq!(
            newest("0.0.5", WINDOWS, UpdateChannel::Beta),
            None,
            "没有 x86_64 包的 0.0.6-preview.1 被跳过，也没有比 0.0.5 更新的可选版本"
        );
        assert_eq!(
            newest("0.0.1", ARM64, UpdateChannel::Beta).as_deref(),
            Some("0.0.6-preview.1")
        );
        assert_eq!(
            newest("0.0.4-beta.2", WINDOWS, UpdateChannel::Beta).as_deref(),
            Some("0.0.5-alpha.1"),
            "x86_64 取不到只有 arm64 包的 0.0.6-preview.1"
        );
    }

    #[test]
    fn unknown_schema_is_rejected() {
        let error = Index::parse(br#"{"schema_version": 2, "releases": []}"#).unwrap_err();
        assert!(matches!(error, UpdateError::UnsupportedSchema(2)));
    }
}
