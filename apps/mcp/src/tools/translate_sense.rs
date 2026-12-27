//! `cloudime_translate_dictionary` 保存词条时的一条释义。

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// 一条释义（保存时 `text` 必填）。
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub struct TranslateSense {
    /// 译文文本。
    pub text: String,

    /// 词性缩写（如 `n.` / `adj.` / `v.`）。
    pub pos: Option<String>,

    /// 读音（日语假名等）。
    pub reading: Option<String>,
}
