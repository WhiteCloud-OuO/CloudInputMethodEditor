//! `cloudime_config_set` 的参数。

use schemars::JsonSchema;
use serde::Deserialize;

/// 原地修改一个配置键（保留注释与其它内容）；写入前校验键名与取值。
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ConfigSetRequest {
    /// 配置节名，如 `input`、`candidate`、`candidate.pinyin_font`。
    pub section: String,

    /// 节内键名，如 `use_jian_pin`、`candidate_count`。
    pub key: String,

    /// 新值：布尔、数字、字符串或字符串数组。
    pub value: serde_json::Value,
}
