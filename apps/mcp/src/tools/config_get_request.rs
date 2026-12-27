//! `cloudime_config_get` 的参数。

use schemars::JsonSchema;
use serde::Deserialize;

/// 读当前配置；不给 `section` 时返回整份配置。
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ConfigGetRequest {
    /// 配置节名，如 `input`、`candidate`、`candidate.pinyin_font`。
    pub section: Option<String>,

    /// 节内键名；只给 `section` 时返回整节。
    pub key: Option<String>,
}
