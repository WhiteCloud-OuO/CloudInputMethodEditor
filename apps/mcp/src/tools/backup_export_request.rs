//! `cloudime_backup_export` 的参数。

use schemars::JsonSchema;
use serde::Deserialize;

/// 导出配置备份 zip。
#[derive(Debug, Deserialize, JsonSchema)]
pub struct BackupExportRequest {
    /// 导出目标 `.zip` 路径（覆盖已有文件）。
    pub destination: String,
}
