//! `cloudime_backup_import` 的参数。

use schemars::JsonSchema;
use serde::Deserialize;

/// 导入设置页导出的配置备份 zip 并应用。
#[derive(Debug, Deserialize, JsonSchema)]
pub struct BackupImportRequest {
    /// 要导入的 `.zip` 配置备份路径。
    pub source: String,

    /// 导入后是否重启输入法服务使其生效，缺省 true。
    pub restart: Option<bool>,
}
